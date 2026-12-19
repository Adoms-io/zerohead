//! Integration tests for Dedicated Skills (`Screen::Skills`) and Unified `/` Slash Commands
//! against a real local `zerohead_server::Server` over WebSocket.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use zerohead_core::harness::EffortLevel;
use zerohead_core::rpc::{AgentsCreateParams, CompaniesCreateParams};
use zerohead_core::{
    AdapterKind, AgentTrust, PersonalSkillsDeleteParams, PersonalSkillsSaveParams,
    PersonalSkillsUndoParams, SkillArgument, SkillFrontmatter, SlashCatalogParams,
    SlashExecuteParams, SlashOutcome, SlashSurface, StandaloneChatCreateParams, StandaloneChatRole,
    StandaloneChatSendParams,
};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, PushMessage, PushTransport, Server};
use zerohead_tui::client::RpcClient;
use zerohead_tui::skills::{
    PERSONAL_SKILLS_API_LEVEL, SkillEditor, SkillsCall, SkillsResult, SkillsState, StorageTarget,
    execute as execute_skills,
};
use zerohead_tui::slash::{
    CatalogKey, SLASH_DISPATCH_API_LEVEL, SlashCall, SlashResult, SlashTarget,
    execute as execute_slash,
};

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

async fn start_test_server() -> (tempfile::TempDir, Server) {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        home: dir.path().join("data"),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(dir.path().join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: EngineConfig {
            tick: Duration::from_millis(20),
            ..EngineConfig::default()
        },
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        update: Default::default(),
        composio_cli: Default::default(),
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(dir.path().join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
    };
    let server = Server::start(config).await.unwrap();
    let fake = zerohead_fake_agent::binary_path();
    server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, fake.to_str())
        .await
        .unwrap();
    (dir, server)
}

#[tokio::test]
async fn dedicated_personal_skills_and_slash_commands_work_against_real_server() {
    let (dir, server) = start_test_server().await;
    let home = dir.path().join("data");
    let (client, login, _rx, _flags) = RpcClient::connect_local(&home, server.address())
        .await
        .unwrap();
    let api_level = login.server.as_ref().map(|s| s.api_level).unwrap_or(0);
    assert!(api_level >= SLASH_DISPATCH_API_LEVEL);

    // 1. Zero-company Personal Skills CRUD (save -> list -> get -> edit -> undo -> delete).
    let mut skills = SkillsState::default();
    assert!(SkillsState::is_supported(api_level, false));
    assert!(api_level >= PERSONAL_SKILLS_API_LEVEL);

    let save_res = execute_skills(
        &client,
        SkillsCall::SavePersonal(PersonalSkillsSaveParams {
            path: "skills/triage.md".into(),
            frontmatter: SkillFrontmatter {
                name: Some("Bug triage".into()),
                description: Some("Triage incoming bugs".into()),
                slash: Some("triage".into()),
                user_invocable: true,
                argument_hint: Some("<issue>".into()),
                surfaces: vec!["chat".into(), "tasks".into()],
                ..Default::default()
            },
            body: "# Bug triage\n\nInspect $ARGUMENTS.".into(),
            message: Some("Create triage skill".into()),
            base_revision: Some("absent".into()),
        }),
    )
    .await;
    let SkillsResult::Saved {
        target: StorageTarget::Personal,
        result,
    } = save_res
    else {
        panic!("expected Saved result");
    };
    let saved = result.expect("save personal skill");
    assert_eq!(saved.skill.summary.slash, "triage");
    assert_eq!(
        saved.skill.summary.argument_hint.as_deref(),
        Some("<issue>")
    );

    // List personal skills + verify `slash.catalog` includes `/triage` in Standalone Chat.
    let list_res = execute_skills(&client, SkillsCall::ListPersonal).await;
    let _ = skills.apply(list_res, None, api_level);
    assert_eq!(skills.personal_skills.len(), 1);

    let key = CatalogKey {
        surface: SlashSurface::Chat,
        company_id: None,
        agent_id: None,
        chat_id: None,
        adapter: Some(AdapterKind::ClaudeCode),
    };
    let cat_res = execute_slash(&client, SlashCall::LoadCatalog(key.clone())).await;
    let SlashResult::CatalogLoaded {
        result: Ok(entries),
        ..
    } = cat_res
    else {
        panic!("expected slash catalog");
    };
    assert!(entries.iter().any(|e| e.name == "triage"));
    assert!(entries.iter().any(|e| e.name == "model"));
    assert!(entries.iter().any(|e| e.name == "compact"));

    // Local harness.commands refresh works (0 tokens).
    let cmd_res = execute_skills(&client, SkillsCall::LoadHarnessCommands { refresh: true }).await;
    let SkillsResult::HarnessCommandsLoaded {
        refreshed: true,
        result: Ok(catalogs),
    } = cmd_res
    else {
        panic!("expected harness commands refresh");
    };
    assert!(
        catalogs
            .iter()
            .any(|c| c.harness == AdapterKind::ClaudeCode)
    );

    // Edit + Undo + Delete personal skill.
    let edit_res = execute_skills(
        &client,
        SkillsCall::SavePersonal(PersonalSkillsSaveParams {
            path: "skills/triage.md".into(),
            frontmatter: saved.skill.frontmatter.clone(),
            body: "# Bug triage v2\n\nInspect $ARGUMENTS carefully.".into(),
            message: Some("Update triage skill".into()),
            base_revision: Some(saved.revision.clone()),
        }),
    )
    .await;
    let SkillsResult::Saved { result, .. } = edit_res else {
        panic!("expected edit save");
    };
    let edited = result.expect("edit save ok");
    let undo_res = execute_skills(
        &client,
        SkillsCall::UndoPersonal(PersonalSkillsUndoParams {
            commit: edited.change.id.clone(),
        }),
    )
    .await;
    assert!(matches!(
        undo_res,
        SkillsResult::Undone { result: Ok(_), .. }
    ));
    let get_res = execute_skills(
        &client,
        SkillsCall::GetPersonal {
            request_gen: 1,
            path: "skills/triage.md".into(),
        },
    )
    .await;
    let SkillsResult::DetailLoaded { result, .. } = get_res else {
        panic!("expected detail");
    };
    let restored = result.expect("detail ok");

    // B1 round-trip against real server: save a skill with arguments, default_model,
    // default_effort, surfaces, slash, argument_hint, user_invocable, edit ONLY the body via
    // SkillEditor, save back, and verify every unedited frontmatter field survives intact.
    let rich_fm = SkillFrontmatter {
        name: Some("Release check".into()),
        description: Some("Verify release readiness".into()),
        when_to_use: Some("Before tagging a release".into()),
        slash: Some("rel".into()),
        user_invocable: true,
        argument_hint: Some("<version> [channel]".into()),
        arguments: vec![
            SkillArgument {
                name: "version".into(),
                description: "Semver version".into(),
                required: true,
                default: None,
            },
            SkillArgument {
                name: "channel".into(),
                description: "Release channel".into(),
                required: false,
                default: Some("stable".into()),
            },
        ],
        surfaces: vec!["chat".into(), "assistants".into()],
        default_model: Some("claude-opus-4-6".into()),
        default_effort: Some("high".into()),
        ..Default::default()
    };
    let rich_save = execute_skills(
        &client,
        SkillsCall::SavePersonal(PersonalSkillsSaveParams {
            path: "skills/release-check.md".into(),
            frontmatter: rich_fm.clone(),
            body: "# Release check\n\nVerify {{version}} on {{channel}}.".into(),
            message: Some("Create rich skill".into()),
            base_revision: Some("absent".into()),
        }),
    )
    .await;
    let SkillsResult::Saved { result, .. } = rich_save else {
        panic!("expected rich save ok");
    };
    let rich_saved = result.expect("rich save ok");
    let mut editor = SkillEditor::from_detail(&rich_saved.skill, StorageTarget::Personal);
    editor.body = "# Release check v2\n\nVerify {{version}} carefully.".into();
    let rt_save = execute_skills(
        &client,
        SkillsCall::SavePersonal(PersonalSkillsSaveParams {
            path: editor.path.clone(),
            frontmatter: editor.frontmatter(),
            body: editor.body.clone(),
            message: Some("Edit body via SkillEditor".into()),
            base_revision: editor.base_revision.clone(),
        }),
    )
    .await;
    let SkillsResult::Saved { result, .. } = rt_save else {
        panic!("expected round-trip save ok");
    };
    let rt_saved = result.expect("round-trip save ok");
    assert_eq!(rt_saved.skill.frontmatter.arguments, rich_fm.arguments);
    assert_eq!(
        rt_saved.skill.frontmatter.default_model,
        rich_fm.default_model
    );
    assert_eq!(
        rt_saved.skill.frontmatter.default_effort,
        rich_fm.default_effort
    );
    assert_eq!(rt_saved.skill.frontmatter.surfaces, rich_fm.surfaces);
    assert_eq!(rt_saved.skill.frontmatter.slash, rich_fm.slash);
    assert_eq!(
        rt_saved.skill.frontmatter.argument_hint,
        rich_fm.argument_hint
    );
    assert_eq!(
        rt_saved.skill.frontmatter.user_invocable,
        rich_fm.user_invocable
    );

    let del_res = execute_skills(
        &client,
        SkillsCall::DeletePersonal(PersonalSkillsDeleteParams {
            path: "skills/triage.md".into(),
            base_revision: Some(restored.revision),
        }),
    )
    .await;
    assert!(matches!(
        del_res,
        SkillsResult::Deleted { result: Ok(_), .. }
    ));

    // 2. Standalone Chat: `/cost` returns command_notice, `/compact` on empty chat returns notice,
    //    and `/usr/local/bin/foo` returns DispatchReady { invocation: None }.
    let created_chat = client
        .call::<_, zerohead_core::StandaloneChatCreateResult>(
            "standalone_chat.create",
            &StandaloneChatCreateParams {
                title: Some("Slash test".into()),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: None,
                company_id: None,
                initial_message: None,
            },
        )
        .await
        .unwrap();
    let chat_id = created_chat.chat.id;

    let cost_res = execute_slash(
        &client,
        SlashCall::Execute {
            request_gen: 1,
            target: SlashTarget::StandaloneChat {
                chat_id: Some(chat_id.clone()),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: None,
                company_id: None,
            },
            params: SlashExecuteParams {
                surface: SlashSurface::Chat,
                input: "/cost".into(),
                company_id: None,
                agent_id: None,
                task_id: None,
                chat_id: Some(chat_id.clone()),
                confirm_agent_update: None,
            },
        },
    )
    .await;
    let SlashResult::Executed {
        result: Ok(SlashOutcome::ControlNotice {
            message: Some(msg), ..
        }),
        ..
    } = cost_res
    else {
        panic!("expected ControlNotice with persisted command_notice");
    };
    assert_eq!(
        msg.message_kind,
        Some(zerohead_core::StandaloneChatMessageKind::CommandNotice)
    );

    // I4: Execute `/compact` on a nonempty Standalone Chat via `standalone_chat.send` and verify
    // the returned ordered user + assistant pair.
    let first_turn = client
        .call::<_, zerohead_core::StandaloneChatSendResult>(
            "standalone_chat.send",
            &StandaloneChatSendParams {
                chat_id: chat_id.clone(),
                content: "Remember the codename is Aurora.".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(first_turn.user_message.role, StandaloneChatRole::User);
    // Wait briefly for the fake-agent turn to settle before compacting.
    for _ in 0..100 {
        let fetched = client
            .call::<_, zerohead_core::StandaloneChatGetResult>(
                "standalone_chat.get",
                &zerohead_core::StandaloneChatGetParams {
                    chat_id: chat_id.clone(),
                    before_message_id: None,
                    limit: Some(20),
                },
            )
            .await
            .unwrap();
        if !fetched.chat.is_running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let compact_turn = client
        .call::<_, zerohead_core::StandaloneChatSendResult>(
            "standalone_chat.send",
            &StandaloneChatSendParams {
                chat_id: chat_id.clone(),
                content: "/compact".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(compact_turn.user_message.role, StandaloneChatRole::User);
    assert_eq!(compact_turn.user_message.content, "/compact");
    assert_eq!(
        compact_turn.assistant_message.role,
        StandaloneChatRole::Assistant
    );
    assert!(compact_turn.user_message.created_at <= compact_turn.assistant_message.created_at);
    // Wait for compaction to finish so subsequent server calls stay clean.
    for _ in 0..100 {
        let fetched = client
            .call::<_, zerohead_core::StandaloneChatGetResult>(
                "standalone_chat.get",
                &zerohead_core::StandaloneChatGetParams {
                    chat_id: chat_id.clone(),
                    before_message_id: None,
                    limit: Some(20),
                },
            )
            .await
            .unwrap();
        if !fetched.chat.is_running {
            let user_pos = fetched
                .messages
                .iter()
                .position(|m| m.id == compact_turn.user_message.id);
            let asst_pos = fetched
                .messages
                .iter()
                .position(|m| m.id == compact_turn.assistant_message.id);
            assert!(
                user_pos.is_some() && asst_pos.is_some() && user_pos < asst_pos,
                "expected user /compact before assistant notice: user={user_pos:?} asst={asst_pos:?}"
            );
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let path_res = execute_slash(
        &client,
        SlashCall::Execute {
            request_gen: 2,
            target: SlashTarget::StandaloneChat {
                chat_id: Some(chat_id.clone()),
                adapter: AdapterKind::ClaudeCode,
                model: None,
                effort: Some(EffortLevel::Medium),
                company_id: None,
            },
            params: SlashExecuteParams {
                surface: SlashSurface::Chat,
                input: "/usr/local/bin/foo".into(),
                company_id: None,
                agent_id: None,
                task_id: None,
                chat_id: Some(chat_id),
                confirm_agent_update: None,
            },
        },
    )
    .await;
    assert!(matches!(
        path_res,
        SlashResult::Executed {
            result: Ok(SlashOutcome::DispatchReady {
                invocation: None,
                ..
            }),
            ..
        }
    ));

    // 3. Company + Assistant: `/model` triggers ConfirmRequired -> confirmed with confirm_agent_update=true,
    //    and `/new` returns `created_thread_id`.
    let company = client
        .create_company(&CompaniesCreateParams {
            name: "Slash Corp".into(),
        })
        .await
        .unwrap();
    let agent = client
        .create_agent(&AgentsCreateParams {
            company_id: company.id.clone(),
            name: "Scout".into(),
            title: "Assistant".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: Some(serde_json::json!({})),
            trust: Some(AgentTrust::Trusted),
            heartbeat_interval_s: None,
            instructions: None,
            introduce: None,
            independent: Some(true),
            paused: Some(true),
            project_ids: None,
            default_project_id: None,
            full_subagent_control: None,
        })
        .await
        .unwrap();

    // Verify slash.catalog works for Assistants surface too.
    let _ = client
        .call::<_, zerohead_core::SlashCatalogResult>(
            "slash.catalog",
            &SlashCatalogParams {
                surface: SlashSurface::Assistants,
                company_id: Some(company.id.clone()),
                agent_id: Some(agent.id.clone()),
                chat_id: None,
                adapter: None,
            },
        )
        .await
        .unwrap();

    // Pick a real catalog model ID for Claude Code so server validation succeeds.
    let models = client
        .call::<_, zerohead_core::harness::HarnessModelsResult>(
            "harness.models",
            &zerohead_core::harness::HarnessModelsParams {
                harness: Some(AdapterKind::ClaudeCode),
                refresh: None,
            },
        )
        .await
        .unwrap();
    let model_id = models.catalogs[0].models[0].id.clone();

    let model_req = execute_slash(
        &client,
        SlashCall::Execute {
            request_gen: 3,
            target: SlashTarget::AssistantNewChat {
                company_id: company.id.clone(),
                agent_id: agent.id.clone(),
            },
            params: SlashExecuteParams {
                surface: SlashSurface::Assistants,
                input: format!("/model {model_id}"),
                company_id: Some(company.id.clone()),
                agent_id: Some(agent.id.clone()),
                task_id: None,
                chat_id: None,
                confirm_agent_update: None,
            },
        },
    )
    .await;
    let SlashResult::Executed {
        result: Ok(SlashOutcome::ConfirmRequired { action_payload, .. }),
        ..
    } = model_req
    else {
        panic!("expected ConfirmRequired before mutating agent default, got {model_req:?}");
    };
    assert_eq!(action_payload.confirm_agent_update, Some(true));

    let confirmed = execute_slash(
        &client,
        SlashCall::Execute {
            request_gen: 4,
            target: SlashTarget::AssistantNewChat {
                company_id: company.id.clone(),
                agent_id: agent.id.clone(),
            },
            params: action_payload,
        },
    )
    .await;
    assert!(matches!(
        confirmed,
        SlashResult::Executed {
            result: Ok(SlashOutcome::ControlNotice { .. }),
            ..
        }
    ));

    let new_thread = execute_slash(
        &client,
        SlashCall::Execute {
            request_gen: 5,
            target: SlashTarget::AssistantNewChat {
                company_id: company.id.clone(),
                agent_id: agent.id.clone(),
            },
            params: SlashExecuteParams {
                surface: SlashSurface::Assistants,
                input: "/new".into(),
                company_id: Some(company.id.clone()),
                agent_id: Some(agent.id.clone()),
                task_id: None,
                chat_id: None,
                confirm_agent_update: None,
            },
        },
    )
    .await;
    assert!(matches!(
        new_thread,
        SlashResult::Executed {
            result: Ok(SlashOutcome::ControlNotice {
                created_thread_id: Some(_),
                ..
            }),
            ..
        }
    ));
}
