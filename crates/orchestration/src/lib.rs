pub mod driver;
pub mod flow;
pub mod hub;
pub mod hub_commands;
pub mod layer;
pub mod pack;
pub mod routine;
pub mod server;

#[cfg(test)]
mod tests {
    use super::flow::{parse_and_check_flow_markdown, starter_flow_markdown};
    use super::hub::OrchestrationHub;
    use super::pack::{
        check_pack_dir, create_workspace_backup, init_pack_dir, restore_workspace_backup,
    };
    use super::routine::{compute_next_fire_timestamp, parse_interval_seconds};
    use openmao_protocol::model::{NodeKind, NoteNodeData, RoutineSchedule};
    use openmao_protocol::rpc::{BridgeEnvelope, BridgeRequest};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn flow_starter_template_validates_cleanly() {
        let md = starter_flow_markdown(Some("release-train"));
        let rep = parse_and_check_flow_markdown(&md, "release-train");
        assert!(rep.ready && rep.errors == 0, "unexpected flow errors: {:?}", rep.problems);
        let flow = rep.flow.expect("parsed flow");
        assert_eq!(flow.name, "release-train");
        assert!(flow.stages.len() >= 3);
    }

    #[test]
    fn flow_detects_unbounded_cycles_and_allows_bounded_loops() {
        let unbounded = r#"# Bad Cycle

```flow
name: bad-cycle

plan: Builder -> review
review: Reviewer -> plan
```

## plan
Do work.

## review
Check work.
"#;
        let rep = parse_and_check_flow_markdown(unbounded, "bad-cycle");
        assert!(rep.errors > 0, "unbounded cycle must fail flow check");

        let bounded = r#"# Bounded Loop

```flow
name: bounded-loop

plan: Builder -> review
review: Reviewer -> ok: done | retry: plan (at most 3 times, then escalate)
escalate: notify the person
done: end
```

## plan
Do work on {{input}}.

## review
Check {{plan.output}} and retry notes {{review.output?}}.

## escalate
Failed after 3 retries.
"#;
        let rep_ok = parse_and_check_flow_markdown(bounded, "bounded-loop");
        assert!(
            rep_ok.ready && rep_ok.errors == 0,
            "bounded loop with optional output? should pass: {:?}",
            rep_ok.problems
        );
    }

    #[test]
    fn flow_detects_unreachable_early_stage_output_and_typos() {
        let early_ref = r#"# Early Ref

```flow
name: early-ref

plan: Builder -> review
review: Reviewer -> done
done: end
```

## plan
Prematurely reading {{review.output}} without `?`.

## review
Review {{plan.output}}.
"#;
        let rep = parse_and_check_flow_markdown(early_ref, "early-ref");
        assert!(rep.errors > 0, "unconditional forward output ref must fail");

        let typo_target = r#"# Typo

```flow
name: typo-flow

plan: Builder -> reveiw
review: Reviewer -> done
done: end
```

## plan
Draft plan.

## review
Check plan.
"#;
        let rep_typo = parse_and_check_flow_markdown(typo_target, "typo-flow");
        assert!(rep_typo.errors > 0);
        assert!(
            rep_typo
                .problems
                .iter()
                .any(|p| p.message.contains("review")),
            "expected Levenshtein suggestion for `review`, got {:?}",
            rep_typo.problems
        );
    }

    #[test]
    fn pack_init_check_and_backup_roundtrip() {
        let _guard = ENV_LOCK.lock().unwrap();
        let tmp = std::env::temp_dir().join(format!("openmao-unit-{}", uuid::Uuid::new_v4()));
        let pack_dir = tmp.join("qa-team");
        init_pack_dir(&pack_dir, Some("qa-team")).expect("init pack");
        let summary = check_pack_dir(&pack_dir).expect("check pack");
        assert!(
            summary.errors.is_empty(),
            "freshly initialized pack must have zero errors: {:?}",
            summary.errors
        );

        std::env::set_var("OPENMAO_HOME", tmp.join("home"));
        let hub = OrchestrationHub::load_or_create();
        let ws = hub.state.read().unwrap().workspaces[0].clone();
        let backup_file = tmp.join("snap.mao-backup");
        let written = create_workspace_backup(&ws, Some(&backup_file)).expect("create backup");
        assert_eq!(written, backup_file);
        let restored = restore_workspace_backup(&backup_file).expect("restore backup");
        assert_eq!(restored.name, ws.name);
        assert_eq!(restored.canvases.len(), ws.canvases.len());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn routine_intervals_and_flow_script_guardrails() {
        let _guard = ENV_LOCK.lock().unwrap();
        assert_eq!(parse_interval_seconds("45s").unwrap(), 45);
        assert_eq!(parse_interval_seconds("15m").unwrap(), 900);
        assert_eq!(parse_interval_seconds("1h30m").unwrap(), 5400);
        assert_eq!(
            compute_next_fire_timestamp(
                &RoutineSchedule::Every {
                    spec: "15m".to_string(),
                    seconds: 900,
                },
                1_700_000_000,
            ),
            Some(1_700_000_900)
        );

        let tmp = std::env::temp_dir().join(format!("openmao-guard-{}", uuid::Uuid::new_v4()));
        std::env::set_var("OPENMAO_HOME", &tmp);
        let hub = OrchestrationHub::load_or_create();
        let (cv_id, ly_name, lead_token) = {
            let mut nav = hub.state.write().unwrap();
            let cv = &mut nav.workspaces[0].canvases[0];
            let ly = &mut cv.layers[0];
            let tok = ly
                .nodes
                .iter()
                .find_map(|n| match &n.kind {
                    NodeKind::Terminal(t) => Some(t.peer_token.clone()),
                    _ => None,
                })
                .expect("lead terminal token");
            // Attach a flow note containing a `script` stage
            let flow_md = r#"# Scripted Deploy

```flow
name: scripted-deploy

build: script `echo ok` -> done
done: end
```
"#;
            let note_id = "note-flow-guard".to_string();
            ly.nodes.push(openmao_protocol::model::CanvasNode {
                id: note_id.clone(),
                title: "Scripted Deploy".to_string(),
                color_hex: "#4685fe".to_string(),
                x: 400.0,
                y: 200.0,
                width: 380.0,
                height: 260.0,
                z_index: 10,
                kind: NodeKind::Note(NoteNodeData {
                    content: flow_md.to_string(),
                    locked: false,
                    binder_id: None,
                }),
            });
            ly.edges.push(openmao_protocol::model::CanvasEdge {
                id: "edge-guard".to_string(),
                from_id: "terminal-1".to_string(),
                to_id: note_id,
                cross_target: None,
            });
            (cv.id.clone(), ly.name.clone(), tok)
        };

        // 1. Agent cannot overwrite a flow note!
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let write_resp = rt.block_on(hub.handle_envelope(BridgeEnvelope {
            caller_peer_id: Some("terminal-1".to_string()),
            caller_peer_token: Some(lead_token),
            request: BridgeRequest::NoteWrite {
                name: "Scripted Deploy".to_string(),
                content: "hacked".to_string(),
            },
        }));
        assert!(
            !write_resp.ok,
            "agents must not be permitted to edit flow notes"
        );

        // 2. Agent/Orchestrator cannot start a flow containing `script` stages (`by_person = false`)!
        let agent_start = hub.start_flow_run(&cv_id, &ly_name, "scripted-deploy", None, false);
        assert!(
            agent_start.is_err(),
            "script-containing flow must require person authorization"
        );

        // 3. Person (`by_person = true`) CAN start the script-containing flow!
        let person_start = hub.start_flow_run(&cv_id, &ly_name, "scripted-deploy", None, true);
        assert!(person_start.is_ok(), "person start failed: {:?}", person_start);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
