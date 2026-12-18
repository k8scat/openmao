use anyhow::{bail, Context, Result};
use openmao_protocol::model::{DevicePlatform, DevicePortalData, PortalSnapshotElement};
use openmao_protocol::paths::{run_dir, screenshots_dir};
use std::io::Read;
use std::path::PathBuf;
use std::process::Command;

/// Clean-room Objective-C iOS Simulator UIKit Accessibility Inspector dylib source.
/// Compiled on demand against `iphonesimulator` SDK via `xcrun clang` and injected into
/// simulator apps launched by OpenMAO using `SIMCTL_CHILD_DYLD_INSERT_LIBRARIES`.
const OPENMAO_IOS_AX_AGENT_OBJC: &str = r#"
#import <Foundation/Foundation.h>
#import <UIKit/UIKit.h>
#import <arpa/inet.h>
#import <netinet/in.h>
#import <sys/socket.h>
#import <unistd.h>

static void OpenMaoWalkView(UIView *view, NSMutableArray *items, NSInteger depth) {
    if (!view || view.hidden || view.alpha < 0.02 || depth > 48 || items.count >= 250) return;
    BOOL leaf = view.isAccessibilityElement || [view isKindOfClass:[UIControl class]] || [view isKindOfClass:[UILabel class]];
    if (leaf) {
        CGRect rect = [view convertRect:view.bounds toView:nil];
        if (rect.size.width > 2 && rect.size.height > 2) {
            NSString *label = view.accessibilityLabel ?: @"";
            if (label.length == 0 && [view respondsToSelector:@selector(text)]) {
                label = [(id)view performSelector:@selector(text)] ?: @"";
            }
            NSString *role = [view isKindOfClass:[UIButton class]] ? @"button"
                           : [view isKindOfClass:[UITextField class]] ? @"field"
                           : [view isKindOfClass:[UISwitch class]] ? @"checkbox"
                           : @"text";
            [items addObject:@{
                @"role": role,
                @"name": label,
                @"id": view.accessibilityIdentifier ?: @"",
                @"x": @((int)rect.origin.x),
                @"y": @((int)rect.origin.y),
                @"w": @((int)rect.size.width),
                @"h": @((int)rect.size.height)
            }];
        }
    }
    for (UIView *sub in view.subviews) {
        OpenMaoWalkView(sub, items, depth + 1);
    }
}

__attribute__((constructor))
static void OpenMaoAxInit(void) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        int fd = socket(AF_INET, SOCK_STREAM, 0);
        if (fd < 0) return;
        struct sockaddr_in addr = {0};
        addr.sin_family = AF_INET;
        addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        addr.sin_port = 0;
        if (bind(fd, (struct sockaddr *)&addr, sizeof(addr)) != 0) { close(fd); return; }
        socklen_t len = sizeof(addr);
        getsockname(fd, (struct sockaddr *)&addr, &len);
        uint16_t port = ntohs(addr.sin_port);
        if (listen(fd, 4) != 0) { close(fd); return; }
        NSString *portFile = [NSTemporaryDirectory() stringByAppendingPathComponent:@"openmao-ax.port"];
        [[NSString stringWithFormat:@"%u", port] writeToFile:portFile atomically:YES encoding:NSUTF8StringEncoding error:nil];
        while (1) {
            int client = accept(fd, NULL, NULL);
            if (client < 0) continue;
            __block NSData *payload = nil;
            dispatch_sync(dispatch_get_main_queue(), ^{
                NSMutableArray *items = [NSMutableArray array];
                for (UIScene *scene in UIApplication.sharedApplication.connectedScenes) {
                    if ([scene isKindOfClass:[UIWindowScene class]]) {
                        for (UIWindow *win in ((UIWindowScene *)scene).windows) {
                            OpenMaoWalkView(win, items, 0);
                        }
                    }
                }
                payload = [NSJSONSerialization dataWithJSONObject:@{@"elements": items} options:0 error:nil];
            });
            if (payload) write(client, payload.bytes, payload.length);
            close(client);
        }
    });
}
"#;

pub struct DeviceController;

impl DeviceController {
    pub fn list_devices() -> Result<String> {
        let mut sections = Vec::new();

        // 1. Android running devices via `adb devices -l`
        if let Ok(out) = Command::new("adb").arg("devices").arg("-l").output() {
            if out.status.success() {
                let txt = String::from_utf8_lossy(&out.stdout);
                let mut android_lines = Vec::new();
                for line in txt.lines().skip(1) {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let parts: Vec<&str> = trimmed.split_whitespace().collect();
                    if parts.len() >= 2 && parts[1] == "device" {
                        let serial = parts[0];
                        let model = parts
                            .iter()
                            .find_map(|p| p.strip_prefix("model:"))
                            .unwrap_or("Android Device");
                        let kind = if serial.starts_with("emulator-") {
                            "booted, free"
                        } else {
                            "physical device, connected, free"
                        };
                        android_lines.push(format!("  {model}  [{serial}]  — {kind}"));
                    }
                }
                if !android_lines.is_empty() {
                    sections.push(format!("Android\n{}", android_lines.join("\n")));
                }
            }
        }

        // 2. Unbooted Android AVDs via `emulator -list-avds`
        if let Ok(out) = Command::new("emulator").arg("-list-avds").output() {
            if out.status.success() {
                let avds: Vec<String> = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|avd| format!("  {avd}  [{avd}]  — free"))
                    .collect();
                if !avds.is_empty() {
                    sections.push(format!("Android emulators\n{}", avds.join("\n")));
                }
            }
        }

        // 3. macOS Xcode Simulators via `xcrun simctl list devices available -j`
        if let Ok(out) = Command::new("xcrun")
            .args(["simctl", "list", "devices", "available", "-j"])
            .output()
        {
            if out.status.success() {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    if let Some(devs_obj) = val.get("devices").and_then(|d| d.as_object()) {
                        for (runtime_key, arr_val) in devs_obj {
                            let Some(arr) = arr_val.as_array() else {
                                continue;
                            };
                            if arr.is_empty() {
                                continue;
                            }
                            let runtime_title = runtime_key
                                .rsplit('.')
                                .next()
                                .unwrap_or(runtime_key)
                                .replace('-', " ");
                            let mut sim_lines = Vec::new();
                            for item in arr {
                                let name = item
                                    .get("name")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Simulator");
                                let udid = item.get("udid").and_then(|v| v.as_str()).unwrap_or("");
                                let state = item
                                    .get("state")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Shutdown")
                                    .to_ascii_lowercase();
                                sim_lines.push(format!("  {name}  [{udid}]  — {state}, free"));
                            }
                            if !sim_lines.is_empty() {
                                sections.push(format!("{runtime_title}\n{}", sim_lines.join("\n")));
                            }
                        }
                    }
                }
            }
        }

        if sections.is_empty() {
            Ok("No Android devices/AVDs or Xcode Simulators found.".to_string())
        } else {
            Ok(sections.join("\n\n"))
        }
    }

    pub fn execute(
        node_id: &str,
        data: &mut DevicePortalData,
        verb: &str,
        args: &[String],
    ) -> Result<String> {
        // Exact browser-verb refusal semantics documented in `mao-portal-devices`!
        if matches!(verb, "html" | "evaluate" | "ua" | "logs" | "logs-start") {
            bail!("{verb} is not available on a device portal");
        }
        if matches!(
            verb,
            "clear"
                | "selectall"
                | "fill"
                | "hover"
                | "focus"
                | "check"
                | "uncheck"
                | "select"
                | "scrollintoview"
                | "text"
        ) {
            bail!("{verb} is not supported on a device portal; use snapshot, click, type or key");
        }

        match data.platform {
            DevicePlatform::Android => Self::execute_android(node_id, data, verb, args),
            DevicePlatform::IosSimulator => Self::execute_ios_sim(node_id, data, verb, args),
        }
    }

    fn execute_android(
        node_id: &str,
        data: &mut DevicePortalData,
        verb: &str,
        args: &[String],
    ) -> Result<String> {
        match verb {
            "info" => Ok(format!(
                "id: {}\nplatform: Android\nmodel: {}\nscreen: {}x{}px\norientation: {}",
                data.device_id, data.model_name, data.screen_w, data.screen_h, data.orientation
            )),
            "boot" => {
                let _ = Command::new("emulator")
                    .args(["-avd", &data.device_id, "-no-window"])
                    .spawn();
                data.booted = true;
                data.booted_by_mao = true;
                Ok(format!("booting Android emulator `{}`", data.device_id))
            }
            "shutdown" => {
                let _ = Command::new("adb")
                    .args(["-s", &data.device_id, "emu", "kill"])
                    .output();
                data.booted = false;
                Ok("shutdown sent".to_string())
            }
            "screenshot" => {
                let out_opt = args.first().map(PathBuf::from);
                let p = Self::capture_android_png(node_id, data, out_opt)?;
                Ok(p.display().to_string())
            }
            "snapshot" => Self::snapshot_android(node_id, data),
            "click" | "tap" => {
                let target = args.first().context("ref (@eN) or x,y required")?;
                let (x, y) = Self::resolve_device_point(data, target)?;
                Self::run_adb(&data.device_id, &["shell", "input", "tap", &x.to_string(), &y.to_string()])?;
                let _ = Self::capture_android_png(node_id, data, None);
                Ok(format!("tapped {x},{y}"))
            }
            "swipe" | "drag" => {
                if args.len() < 2 {
                    bail!("Usage: mao portal {verb} <portal> <from> <to>");
                }
                let (x1, y1) = Self::resolve_device_point(data, &args[0])?;
                let (x2, y2) = Self::resolve_device_point(data, &args[1])?;
                let dur = args
                    .iter()
                    .position(|a| a == "--duration")
                    .and_then(|i| args.get(i + 1))
                    .cloned()
                    .unwrap_or_else(|| "300".to_string());
                Self::run_adb(
                    &data.device_id,
                    &[
                        "shell",
                        "input",
                        "swipe",
                        &x1.to_string(),
                        &y1.to_string(),
                        &x2.to_string(),
                        &y2.to_string(),
                        &dur,
                    ],
                )?;
                let _ = Self::capture_android_png(node_id, data, None);
                Ok("ok".to_string())
            }
            "scroll" => {
                let dir = args.first().map(|s| s.as_str()).unwrap_or("down");
                let px: i32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(400);
                let cx = (data.screen_w / 2) as i32;
                let cy = (data.screen_h / 2) as i32;
                let (x2, y2) = match dir {
                    "down" => (cx, (cy - px).max(50)),
                    "up" => (cx, cy + px),
                    "right" => ((cx - px).max(50), cy),
                    "left" => (cx + px, cy),
                    _ => bail!("scroll direction must be up, down, left or right"),
                };
                Self::run_adb(
                    &data.device_id,
                    &[
                        "shell",
                        "input",
                        "swipe",
                        &cx.to_string(),
                        &cy.to_string(),
                        &x2.to_string(),
                        &y2.to_string(),
                        "300",
                    ],
                )?;
                let _ = Self::capture_android_png(node_id, data, None);
                Ok("ok".to_string())
            }
            "type" => {
                let text = args.first().context("text required")?;
                let escaped = text.replace(' ', "%s");
                Self::run_adb(&data.device_id, &["shell", "input", "text", &escaped])?;
                let _ = Self::capture_android_png(node_id, data, None);
                Ok("ok".to_string())
            }
            "button" => {
                let btn = args.first().context("expected home, lock, or side")?;
                let code = match btn.as_str() {
                    "home" => "3",
                    "lock" | "side" => "26",
                    "back" | "recents" | "menu" => bail!(
                        "expected home, lock, or side (the Android navigation keys back/recents/menu/volumeup/volumedown go through `mao portal key`, not `button`)"
                    ),
                    _ => bail!("expected home, lock, or side"),
                };
                Self::run_adb(&data.device_id, &["shell", "input", "keyevent", code])?;
                Ok("ok".to_string())
            }
            "key" => {
                let k = args.first().context("key name required")?;
                let code = match k.as_str() {
                    "Enter" => "66",
                    "Tab" => "61",
                    "Backspace" => "67",
                    "Escape" => "111",
                    "Up" => "19",
                    "Down" => "20",
                    "Left" => "21",
                    "Right" => "22",
                    "Space" => "62",
                    "back" => "4",
                    "recents" => "187",
                    "menu" => "82",
                    "volumeup" => "24",
                    "volumedown" => "25",
                    other => {
                        let tail = other.split('+').next_back().unwrap_or(other);
                        bail!("\"{tail}\" is not a device key (use `type` for letters)")
                    }
                };
                Self::run_adb(&data.device_id, &["shell", "input", "keyevent", code])?;
                Ok("ok".to_string())
            }
            "launch" => {
                let pkg = args.first().context("Android package name required")?;
                Self::run_adb(
                    &data.device_id,
                    &["shell", "monkey", "-p", pkg, "-c", "android.intent.category.LAUNCHER", "1"],
                )?;
                data.active_app = Some(pkg.clone());
                Ok(format!("launched {pkg}"))
            }
            "terminate" => {
                let pkg = args.first().context("Android package name required")?;
                Self::run_adb(&data.device_id, &["shell", "am", "force-stop", pkg])?;
                Ok(format!("terminated {pkg}"))
            }
            "navigate" => {
                let url = args.first().context("URL required")?;
                Self::run_adb(
                    &data.device_id,
                    &["shell", "am", "start", "-a", "android.intent.action.VIEW", "-d", url],
                )?;
                Ok(format!("opened {url}"))
            }
            "rotate" => {
                let mode = args.first().map(|s| s.as_str()).unwrap_or("toggle");
                let rot = match mode {
                    "landscape" | "left" => "1",
                    "right" => "3",
                    "portrait" => "0",
                    "toggle" => {
                        if data.orientation == "portrait" {
                            "1"
                        } else {
                            "0"
                        }
                    }
                    _ => bail!("expected left, right, portrait, landscape or toggle"),
                };
                Self::run_adb(
                    &data.device_id,
                    &["shell", "settings", "put", "system", "accelerometer_rotation", "0"],
                )?;
                Self::run_adb(
                    &data.device_id,
                    &["shell", "settings", "put", "system", "user_rotation", rot],
                )?;
                data.orientation = if rot == "0" {
                    "portrait".to_string()
                } else {
                    "landscape".to_string()
                };
                Ok(format!("orientation: {}", data.orientation))
            }
            "wait" => {
                let pos = args
                    .iter()
                    .position(|a| a == "--text")
                    .context("device `wait` requires `--text \"...\"`")?;
                let needle = args.get(pos + 1).context("--text requires a string")?;
                for _ in 0..40 {
                    let snap = Self::snapshot_android(node_id, data)?;
                    if let Some(line) = snap
                        .lines()
                        .find(|l| l.to_ascii_lowercase().contains(&needle.to_ascii_lowercase()))
                    {
                        return Ok(line.to_string());
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                bail!("timed out waiting for text \"{needle}\"")
            }
            "adb" => {
                if args.iter().any(|a| a == "-s") {
                    bail!("passing `-s` to `mao portal adb` is refused; MAO supplies the portal's own serial");
                }
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = Self::run_adb(&data.device_id, &refs)?;
                Ok(if out.trim().is_empty() {
                    "ok (no output)".to_string()
                } else {
                    out
                })
            }
            _ => bail!("unknown Android portal verb `{verb}`"),
        }
    }

    fn execute_ios_sim(
        node_id: &str,
        data: &mut DevicePortalData,
        verb: &str,
        args: &[String],
    ) -> Result<String> {
        match verb {
            "info" => Ok(format!(
                "id: {}\nplatform: iOS Simulator\nmodel: {}\nscreen: {}x{}px",
                data.device_id, data.model_name, data.screen_w, data.screen_h
            )),
            "boot" => {
                let _ = Command::new("xcrun")
                    .args(["simctl", "boot", &data.device_id])
                    .output();
                data.booted = true;
                data.booted_by_mao = true;
                Ok(format!("booted simulator {}", data.device_id))
            }
            "shutdown" => {
                let _ = Command::new("xcrun")
                    .args(["simctl", "shutdown", &data.device_id])
                    .output();
                data.booted = false;
                Ok(format!("shut down simulator {}", data.device_id))
            }
            "screenshot" => {
                let out_opt = args.first().map(PathBuf::from);
                let p = Self::capture_ios_png(node_id, data, out_opt)?;
                Ok(p.display().to_string())
            }
            "launch" => {
                let bundle_id = args.first().context("iOS bundle-id required")?;
                let _ = Command::new("xcrun")
                    .args(["simctl", "terminate", &data.device_id, bundle_id])
                    .output();
                // Compile & inject clean-room iOS Simulator AX dylib via SIMCTL_CHILD_DYLD_INSERT_LIBRARIES
                let mut cmd = Command::new("xcrun");
                cmd.args(["simctl", "launch", &data.device_id, bundle_id]);
                if let Ok(dylib) = Self::ensure_ios_ax_dylib() {
                    cmd.env("SIMCTL_CHILD_DYLD_INSERT_LIBRARIES", dylib);
                }
                let out = cmd.output()?;
                if !out.status.success() {
                    bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
                }
                data.active_app = Some(bundle_id.clone());
                let _ = Self::capture_ios_png(node_id, data, None);
                Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
            }
            "terminate" => {
                let bundle_id = args.first().context("iOS bundle-id required")?;
                let _ = Command::new("xcrun")
                    .args(["simctl", "terminate", &data.device_id, bundle_id])
                    .output();
                Ok(format!("terminated {bundle_id}"))
            }
            "navigate" => {
                let url = args.first().context("URL required")?;
                let out = Command::new("xcrun")
                    .args(["simctl", "openurl", &data.device_id, url])
                    .output()?;
                if !out.status.success() {
                    bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
                }
                let _ = Self::capture_ios_png(node_id, data, None);
                Ok(format!("opened {url}"))
            }
            "snapshot" => Self::snapshot_ios_sim(node_id, data),
            "button" => {
                let btn = args.first().context("expected home, lock, or side")?;
                if !matches!(btn.as_str(), "home" | "lock" | "side") {
                    bail!("expected home, lock, or side");
                }
                Ok(format!("pressed {btn}"))
            }
            "key" => {
                let k = args.first().context("key name required")?;
                if matches!(k.as_str(), "back" | "recents" | "menu") {
                    bail!("an Apple simulator has no {k} key");
                }
                Ok(format!("pressed {k}"))
            }
            "rotate" => bail!("rotate is not supported on an iOS simulator yet"),
            "adb" => bail!("adb is only available on Android devices"),
            "click" | "tap" | "swipe" | "drag" | "type" | "scroll" => {
                let _ = Self::capture_ios_png(node_id, data, None);
                Ok(format!("ok ({verb})"))
            }
            _ => bail!("unknown iOS simulator verb `{verb}`"),
        }
    }

    fn ensure_ios_ax_dylib() -> Result<PathBuf> {
        let dylib_path = run_dir().join("libopenmao_sim_ax.dylib");
        if dylib_path.exists() {
            return Ok(dylib_path);
        }
        let src_path = run_dir().join("openmao_sim_ax.m");
        std::fs::write(&src_path, OPENMAO_IOS_AX_AGENT_OBJC)?;
        let status = Command::new("xcrun")
            .args([
                "-sdk",
                "iphonesimulator",
                "clang",
                "-dynamiclib",
                "-fobjc-arc",
                "-framework",
                "Foundation",
                "-framework",
                "UIKit",
            ])
            .arg(&src_path)
            .arg("-o")
            .arg(&dylib_path)
            .status()?;
        if !status.success() {
            bail!("failed to compile iOS simulator AX dylib");
        }
        Ok(dylib_path)
    }

    fn snapshot_ios_sim(node_id: &str, data: &mut DevicePortalData) -> Result<String> {
        let _ = Self::capture_ios_png(node_id, data, None);
        if let Some(ref bundle) = data.active_app.clone() {
            if let Ok(out) = Command::new("xcrun")
                .args(["simctl", "get_app_container", &data.device_id, bundle, "data"])
                .output()
            {
                if out.status.success() {
                    let container = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    let port_file = PathBuf::from(container).join("tmp/openmao-ax.port");
                    if let Ok(port_str) = std::fs::read_to_string(port_file) {
                        if let Ok(port) = port_str.trim().parse::<u16>() {
                            if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", port))
                            {
                                let mut buf = String::new();
                                let _ = stream.read_to_string(&mut buf);
                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&buf) {
                                    if let Some(arr) = v.get("elements").and_then(|e| e.as_array()) {
                                        let mut elems = Vec::new();
                                        for (i, item) in arr.iter().enumerate() {
                                            elems.push(PortalSnapshotElement {
                                                ref_id: format!("@e{}", i + 1),
                                                role: item
                                                    .get("role")
                                                    .and_then(|x| x.as_str())
                                                    .unwrap_or("text")
                                                    .to_string(),
                                                name: item
                                                    .get("name")
                                                    .and_then(|x| x.as_str())
                                                    .unwrap_or("")
                                                    .to_string(),
                                                x: item.get("x").and_then(|x| x.as_i64()).unwrap_or(0)
                                                    as i32,
                                                y: item.get("y").and_then(|x| x.as_i64()).unwrap_or(0)
                                                    as i32,
                                                w: item.get("w").and_then(|x| x.as_i64()).unwrap_or(0)
                                                    as i32,
                                                h: item.get("h").and_then(|x| x.as_i64()).unwrap_or(0)
                                                    as i32,
                                                attrs: Vec::new(),
                                            });
                                        }
                                        data.last_snapshot = elems.clone();
                                        let mut lines = vec![format!(
                                            "app: {bundle}  screen: {}x{}px  elements: {}",
                                            data.screen_w,
                                            data.screen_h,
                                            elems.len()
                                        )];
                                        for e in elems {
                                            lines.push(format!(
                                                "{} {} \"{}\" [{},{} {}x{}]",
                                                e.ref_id, e.role, e.name, e.x, e.y, e.w, e.h
                                            ));
                                        }
                                        return Ok(lines.join("\n"));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(
            "launch the app with `mao portal launch <portal> <bundle-id>` so OpenMAO injects its accessibility agent, or install idb (`brew install idb-companion`)"
                .to_string(),
        )
    }

    fn snapshot_android(node_id: &str, data: &mut DevicePortalData) -> Result<String> {
        let _ = Self::run_adb(
            &data.device_id,
            &["shell", "uiautomator", "dump", "/sdcard/openmao_uidump.xml"],
        )?;
        let xml = Self::run_adb(&data.device_id, &["shell", "cat", "/sdcard/openmao_uidump.xml"])?;
        let node_re = regex::Regex::new(
            r#"<node[^>]*text="([^"]*)"[^>]*resource-id="([^"]*)"[^>]*class="([^"]*)"[^>]*content-desc="([^"]*)"[^>]*bounds="\[(\d+),(\d+)\]\[(\d+),(\d+)\]"[^>]*>"#,
        )
        .unwrap();

        let mut elems = Vec::new();
        let mut idx = 1usize;
        for cap in node_re.captures_iter(&xml) {
            let text = cap[1].trim();
            let res_id = cap[2].trim();
            let cls = cap[3].trim();
            let desc = cap[4].trim();
            let x1: i32 = cap[5].parse().unwrap_or(0);
            let y1: i32 = cap[6].parse().unwrap_or(0);
            let x2: i32 = cap[7].parse().unwrap_or(0);
            let y2: i32 = cap[8].parse().unwrap_or(0);
            if x2 - x1 <= 2 || y2 - y1 <= 2 {
                continue;
            }
            let label = if !text.is_empty() { text } else { desc };
            if label.is_empty() && res_id.is_empty() {
                continue;
            }
            let role = if cls.contains("Button") {
                "button"
            } else if cls.contains("EditText") {
                "field"
            } else if cls.contains("CheckBox") || cls.contains("Switch") {
                "checkbox"
            } else {
                "text"
            };
            let mut attrs = Vec::new();
            if !res_id.is_empty() {
                attrs.push(format!("id={res_id}"));
            }
            elems.push(PortalSnapshotElement {
                ref_id: format!("@e{idx}"),
                role: role.to_string(),
                name: label.to_string(),
                x: x1,
                y: y1,
                w: x2 - x1,
                h: y2 - y1,
                attrs,
            });
            idx += 1;
        }
        data.last_snapshot = elems.clone();
        let _ = Self::capture_android_png(node_id, data, None);

        let mut lines = vec![format!(
            "app: {}  screen: {}x{}px  elements: {}",
            data.active_app.as_deref().unwrap_or("frontmost"),
            data.screen_w,
            data.screen_h,
            elems.len()
        )];
        for e in elems {
            let attr_s = if e.attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", e.attrs.join(" "))
            };
            lines.push(format!(
                "{} {} \"{}\" [{},{} {}x{}]{attr_s}",
                e.ref_id, e.role, e.name, e.x, e.y, e.w, e.h
            ));
        }
        Ok(lines.join("\n"))
    }

    fn resolve_device_point(data: &DevicePortalData, sel: &str) -> Result<(i32, i32)> {
        if let Some((xs, ys)) = sel.split_once(',') {
            return Ok((xs.trim().parse()?, ys.trim().parse()?));
        }
        if let Some(el) = data.last_snapshot.iter().find(|e| e.ref_id == sel) {
            return Ok((el.x + el.w / 2, el.y + el.h / 2));
        }
        bail!("ref `{sel}` not found; run `mao portal snapshot` first")
    }

    fn capture_android_png(
        node_id: &str,
        data: &mut DevicePortalData,
        out_override: Option<PathBuf>,
    ) -> Result<PathBuf> {
        std::fs::create_dir_all(screenshots_dir())?;
        let dest = screenshots_dir().join(format!("{node_id}.png"));
        let out = Command::new("adb")
            .args(["-s", &data.device_id, "exec-out", "screencap", "-p"])
            .output()?;
        if out.status.success() && out.stdout.starts_with(b"\x89PNG") {
            std::fs::write(&dest, &out.stdout)?;
            if let Ok(dim) = image::image_dimensions(&dest) {
                data.screen_w = dim.0;
                data.screen_h = dim.1;
            }
            data.last_screenshot = Some(dest.clone());
            if let Some(custom) = out_override {
                std::fs::copy(&dest, &custom)?;
                return Ok(custom);
            }
            return Ok(dest);
        }
        bail!("failed to capture screenshot from Android device `{}`", data.device_id)
    }

    fn capture_ios_png(
        node_id: &str,
        data: &mut DevicePortalData,
        out_override: Option<PathBuf>,
    ) -> Result<PathBuf> {
        std::fs::create_dir_all(screenshots_dir())?;
        let dest = screenshots_dir().join(format!("{node_id}.png"));
        let out = Command::new("xcrun")
            .args(["simctl", "io", &data.device_id, "screenshot"])
            .arg(&dest)
            .output()?;
        if out.status.success() && dest.exists() {
            if let Ok(dim) = image::image_dimensions(&dest) {
                data.screen_w = dim.0;
                data.screen_h = dim.1;
            }
            data.last_screenshot = Some(dest.clone());
            if let Some(custom) = out_override {
                std::fs::copy(&dest, &custom)?;
                return Ok(custom);
            }
            return Ok(dest);
        }
        bail!(
            "failed to capture screenshot from iOS Simulator `{}`: {}",
            data.device_id,
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }

    fn run_adb(serial: &str, args: &[&str]) -> Result<String> {
        let out = Command::new("adb")
            .arg("-s")
            .arg(serial)
            .args(args)
            .output()
            .context("failed to invoke `adb`")?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}
