//! `kb` NGC branch (`TrustTier::T0`): Activity feed, metrics history & alerts,
//! self-healing rules, offline Help articles, Knowledge Bank solutions & FTS5 memories,
//! AI Chat/Agent conversations & headless turns, SearXNG search, shell sandbox,
//! and real-time `metrics.sample` / `alert.fired` subscriptions.

use gap_core::error::{NgcErrorCode, NgcErrorInfo};
use gap_ngc_sdk::connector::{BoxStream, CallScope, Connector, NgcResult};
use gap_proto::ngc::v1::{
    DescribeRequest, DescribeResponse, Event, MutateRequest, MutateResponse, QueryRequest,
    QueryResponse, SideEffectHint, SubscribeRequest,
};
use serde_json::{Value, json};

use super::{
    BranchOpSpec, MutationCache, arg_bool, arg_i64, arg_opt_str, arg_req_str, arg_str, arg_u32,
    arg_u64, arg_usize, build_describe_response, deserialize_input, extract_raw_map,
    normalize_branch_op, payload_map, query_one, resolve_topics, subscribe_sse_topics, to_ngc_err,
};
use crate::commands::{
    activity::{self, ActivityFilter},
    activity_feed,
    agent_loop::{self, HeadlessChatRequest},
    ai_chat::{self, AiChatHistoryMessage, AiChatRequest},
    alerts::{self, AlertRule},
    kb_articles, knowledge_bank, labs, metrics_collector, metrics_store, searxng, self_heal,
    shell_sandbox,
};
use crate::helpers::run_blocking;

pub(crate) const TYPES_SDL: &str = r#"
type KbPayload {
  ok: Boolean!
  data: JSON
}

type KbEvent {
  topic: String!
  data: JSON
}
"#;

pub(crate) const OPS: &[BranchOpSpec] = &[
    BranchOpSpec::query("activityQuery", "KbPayload!", "Query local SQLite action history."),
    BranchOpSpec::query("activityFeed", "KbPayload!", "Merged timeline across activity, self-heal, alerts, and transfers."),
    BranchOpSpec::query("metricsHistory", "KbPayload!", "Query historical CPU/memory/network/disk samples."),
    BranchOpSpec::query("metricsHealth", "KbPayload!", "Inspect metrics writer health and dropped batch counters."),
    BranchOpSpec::query("alertsRules", "KbPayload!", "List threshold alert rules."),
    BranchOpSpec::query("alertsEvents", "KbPayload!", "List recently fired threshold alert events."),
    BranchOpSpec::query("selfHealRules", "KbPayload!", "List autonomous container/VM self-healing rules."),
    BranchOpSpec::query("selfHealLog", "KbPayload!", "List recent self-healing execution log entries."),
    BranchOpSpec::query("selfHealEnabled", "KbPayload!", "Read global self-healing kill-switch state."),
    BranchOpSpec::query("kbArticlesList", "KbPayload!", "List offline Colima Help articles for a locale."),
    BranchOpSpec::query("kbArticleGet", "KbPayload!", "Fetch a full offline Help article by slug."),
    BranchOpSpec::query("kbArticlesSearch", "KbPayload!", "Full-text search offline Colima Help articles.")
        .with_schema(r#"{"type":"object","properties":{"query":{"type":"string"},"locale":{"type":"string","enum":["en","vi","ja","zh"]}},"required":["query"]}"#)
        .with_example("Search help articles for rosetta", "{ kbArticlesSearch(input: { query: \"rosetta\", locale: \"en\" }) { ok data } }"),
    BranchOpSpec::query("kbQuery", "KbPayload!", "Query Knowledge Bank troubleshooting solutions and anti-patterns.")
        .with_schema(r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}"#),
    BranchOpSpec::query("kbMemoriesAll", "KbPayload!", "List all stored agent preference and context memories."),
    BranchOpSpec::query("kbMemoriesSearch", "KbPayload!", "FTS5 search agent memories.")
        .with_schema(r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}"#),
    BranchOpSpec::query("aiConversations", "KbPayload!", "List saved AI chat conversations."),
    BranchOpSpec::query("aiHistory", "KbPayload!", "Load message history for an AI chat conversation."),
    BranchOpSpec::query("aiModels", "KbPayload!", "List models exposed by an AI provider endpoint."),
    BranchOpSpec::query("aiSearch", "KbPayload!", "Search public documentation via configured SearXNG instances."),
    BranchOpSpec::query("aiFetchPage", "KbPayload!", "Fetch and sanitize a web page into Markdown for diagnostics."),
    BranchOpSpec::query("sandboxClassify", "KbPayload!", "Classify a shell command into safe/confirm/blocked without running it."),
    BranchOpSpec::query("labsList", "KbPayload!", "List built-in offline Interactive Labs and completion progress."),
    BranchOpSpec::query("labGet", "KbPayload!", "Fetch full step details and verification status for one lab."),
    // Mutations
    BranchOpSpec::mutation("activityExport", SideEffectHint::SeNone, "KbPayload!", "Export merged activity feed to JSON or CSV."),
    BranchOpSpec::mutation("metricsSetInterval", SideEffectHint::SeNone, "KbPayload!", "Adjust live metrics sampling interval in milliseconds."),
    BranchOpSpec::mutation("alertsSaveRule", SideEffectHint::SeNone, "KbPayload!", "Create or update a threshold alert rule."),
    BranchOpSpec::mutation("alertsDeleteRule", SideEffectHint::SeIrreversible, "KbPayload!", "Delete a threshold alert rule."),
    BranchOpSpec::mutation("alertsBacktest", SideEffectHint::SeNone, "KbPayload!", "Backtest an alert rule against stored metrics history."),
    BranchOpSpec::mutation("selfHealSaveRule", SideEffectHint::SeNone, "KbPayload!", "Update a self-healing rule mode, threshold, or cap.")
        .with_schema(r#"{"type":"object","properties":{"id":{"type":"string"},"enabled":{"type":"boolean"},"mode":{"type":"string","enum":["suggest","auto"]},"threshold":{"type":"number"}},"required":["id"]}"#),
    BranchOpSpec::mutation("selfHealSetEnabled", SideEffectHint::SeNone, "KbPayload!", "Toggle global self-healing kill switch."),
    BranchOpSpec::mutation("kbFeedback", SideEffectHint::SeNone, "KbPayload!", "Upvote or downvote a Knowledge Bank solution."),
    BranchOpSpec::mutation("kbSaveSolution", SideEffectHint::SeNone, "KbPayload!", "Save a structured troubleshooting solution to Knowledge Bank."),
    BranchOpSpec::mutation("kbLearn", SideEffectHint::SeNone, "KbPayload!", "Record a quick error-pattern -> solution pair."),
    BranchOpSpec::mutation("kbSaveAntiPattern", SideEffectHint::SeNone, "KbPayload!", "Record a known anti-pattern to avoid in future triage."),
    BranchOpSpec::mutation("kbMemoryAdd", SideEffectHint::SeNone, "KbPayload!", "Add a persistent user/environment memory entry."),
    BranchOpSpec::mutation("kbMemoryUpdate", SideEffectHint::SeNone, "KbPayload!", "Update a stored memory entry."),
    BranchOpSpec::mutation("kbMemoryDelete", SideEffectHint::SeIrreversible, "KbPayload!", "Delete a stored memory entry."),
    BranchOpSpec::mutation("aiChat", SideEffectHint::SeNone, "KbPayload!", "Execute a non-streaming AI chat completion."),
    BranchOpSpec::mutation("aiConversationCreate", SideEffectHint::SeNone, "KbPayload!", "Create a new AI chat conversation."),
    BranchOpSpec::mutation("aiConversationRename", SideEffectHint::SeNone, "KbPayload!", "Rename an existing AI chat conversation."),
    BranchOpSpec::mutation("aiConversationDelete", SideEffectHint::SeIrreversible, "KbPayload!", "Delete an AI chat conversation and its messages."),
    BranchOpSpec::mutation("aiSaveMessage", SideEffectHint::SeNone, "KbPayload!", "Append a message to an AI chat conversation."),
    BranchOpSpec::mutation("aiClearHistory", SideEffectHint::SeIrreversible, "KbPayload!", "Clear messages in an AI chat conversation."),
    BranchOpSpec::mutation("aiHeadlessChat", SideEffectHint::SeNone, "KbPayload!", "Run ColimaUI headless multi-step AI agent loop."),
    BranchOpSpec::mutation("sandboxExecute", SideEffectHint::SeNone, "KbPayload!", "Classify and execute a safe diagnostic shell command."),
    BranchOpSpec::mutation("sandboxExecuteApproved", SideEffectHint::SeNone, "KbPayload!", "Execute an explicitly user-approved shell command."),
    BranchOpSpec::mutation("labVerifyStep", SideEffectHint::SeNone, "KbPayload!", "Run closed-allowlist verification for one Interactive Lab step."),
    BranchOpSpec::mutation("labReset", SideEffectHint::SeNone, "KbPayload!", "Reset recorded completion progress for one Interactive Lab."),
    // Subscription
    BranchOpSpec::subscription("metricsAndAlerts", "(topics: [String!])", "KbEvent!", "Stream live container metrics samples and threshold alert events."),
];

#[derive(Debug, Default)]
pub struct KbConnector {
    cache: MutationCache,
    gateway: crate::gap::GatewayRef,
}

impl KbConnector {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_gateway_ref(gateway: crate::gap::GatewayRef) -> Self {
        Self {
            cache: MutationCache::default(),
            gateway,
        }
    }

    fn labs_dir(&self) -> std::path::PathBuf {
        if crate::path_util::is_test_environment() {
            if let Some(gw) = self.gateway.try_resolve() {
                return gw.base_dir().join("labs");
            }
        }
        labs::default_labs_dir()
    }
}

impl Connector for KbConnector {
    async fn describe(&self, req: DescribeRequest, _scope: CallScope) -> NgcResult<DescribeResponse> {
        Ok(build_describe_response(
            &req,
            "kb",
            TYPES_SDL,
            OPS,
            &["ActivityEntry", "AlertRule", "SelfHealRule", "KnowledgeArticle", "Memory", "AiConversation"],
            &["RECORDS", "TRIGGERS", "HEALS", "RECALLS"],
            "Activity timeline, metrics/alerts, self-heal, KB & AI assistant store",
        ))
    }

    async fn query(&self, req: QueryRequest, _scope: CallScope) -> NgcResult<BoxStream<QueryResponse>> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let op = normalize_branch_op("kb", &req.operation);
        let data: Value = match op {
            "activityQuery" => {
                let filter: ActivityFilter = deserialize_input(&raw).unwrap_or_default();
                let rows = run_blocking(move || activity::query(&filter))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(rows).map_err(to_ngc_err)?
            }
            "activityFeed" => {
                let filter: ActivityFilter = deserialize_input(&raw).unwrap_or_default();
                let feed = run_blocking(move || Ok(activity_feed::feed(&filter)))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(feed).map_err(to_ngc_err)?
            }
            "metricsHistory" => {
                let from_ms = arg_i64(&raw, &["from", "fromMs", "from_ms"]).unwrap_or(0);
                let to_ms = arg_i64(&raw, &["to", "toMs", "to_ms"]).unwrap_or(i64::MAX / 2);
                let ids: Vec<String> = raw
                    .get("containers")
                    .or_else(|| raw.get("input").and_then(|i| i.get("containers")))
                    .and_then(|v| match v {
                        Value::String(s) => Some(
                            s.split(',')
                                .map(|p| p.trim().to_owned())
                                .filter(|p| !p.is_empty())
                                .collect(),
                        ),
                        Value::Array(arr) => Some(
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_owned)
                                .collect(),
                        ),
                        _ => None,
                    })
                    .unwrap_or_default();
                let series = run_blocking(move || metrics_store::history(from_ms, to_ms, &ids))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(series).map_err(to_ngc_err)?
            }
            "metricsHealth" => {
                serde_json::to_value(metrics_store::health(metrics_store::is_writing()))
                    .map_err(to_ngc_err)?
            }
            "alertsRules" => serde_json::to_value(alerts::alerts_list_rules().await.map_err(to_ngc_err)?)
                .map_err(to_ngc_err)?,
            "alertsEvents" => {
                let limit = arg_i64(&raw, &["limit"]);
                serde_json::to_value(alerts::alerts_recent_events(limit).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "selfHealRules" => {
                serde_json::to_value(self_heal::self_heal_list_rules().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "selfHealLog" => {
                let limit = arg_i64(&raw, &["limit"]);
                serde_json::to_value(self_heal::self_heal_recent_log(limit).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "selfHealEnabled" => Value::Bool(self_heal::self_heal_is_enabled().await),
            "kbArticlesList" => {
                let locale = arg_str(&raw, &["locale"], "en");
                serde_json::to_value(kb_articles::kb_list_articles(locale).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "kbArticleGet" => {
                let slug = arg_req_str(&raw, &["slug"], "slug")?;
                let locale = arg_str(&raw, &["locale"], "en");
                serde_json::to_value(kb_articles::kb_get_article(slug, locale).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "kbArticlesSearch" => {
                let query = arg_str(&raw, &["query", "q"], "");
                let locale = arg_str(&raw, &["locale"], "en");
                serde_json::to_value(kb_articles::kb_search_articles(query, locale).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "kbQuery" => {
                let error_text = arg_req_str(&raw, &["errorText", "error_text", "query"], "errorText")?;
                serde_json::to_value(knowledge_bank::kb_query(error_text).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "kbMemoriesAll" => {
                serde_json::to_value(knowledge_bank::get_all_memories().await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "kbMemoriesSearch" => {
                let query = arg_str(&raw, &["query", "q"], "");
                let limit = arg_u32(&raw, &["limit"]).unwrap_or(5);
                serde_json::to_value(knowledge_bank::search_memory(query, limit).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "aiConversations" => {
                let include_a2a = arg_bool(&raw, &["includeA2a", "include_a2a"], false);
                serde_json::to_value(
                    ai_chat::ai_chat_list_conversations_filtered(include_a2a)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "aiHistory" => {
                let cid = arg_opt_str(&raw, &["conversationId", "conversation_id"]).map(str::to_owned);
                serde_json::to_value(ai_chat::ai_chat_load_history(cid).await.map_err(to_ngc_err)?)
                    .map_err(to_ngc_err)?
            }
            "aiModels" => {
                let provider = arg_str(&raw, &["provider"], "");
                let api_key = arg_str(&raw, &["apiKey", "api_key"], "");
                let endpoint = arg_str(&raw, &["endpoint"], "");
                Value::String(
                    ai_chat::ai_list_models(provider, api_key, endpoint)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "aiSearch" => {
                let query = arg_req_str(&raw, &["query"], "query")?;
                let instances = super::arg_vec_str(&raw, &["instances"]);
                let inst_opt = if instances.is_empty() { None } else { Some(instances) };
                let max_results = arg_usize(&raw, &["maxResults", "max_results"]);
                let timeout_secs = arg_u64(&raw, &["timeoutSecs", "timeout_secs"]);
                serde_json::to_value(
                    searxng::searxng_search(query, inst_opt, max_results, timeout_secs)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "aiFetchPage" => {
                let url = arg_req_str(&raw, &["url"], "url")?;
                let max_length = arg_usize(&raw, &["maxLength", "max_length"]);
                let mode = arg_opt_str(&raw, &["mode"]).map(str::to_owned);
                Value::String(
                    searxng::fetch_page_as_markdown(url, max_length, mode)
                        .await
                        .map_err(to_ngc_err)?,
                )
            }
            "sandboxClassify" => {
                let command = arg_req_str(&raw, &["command"], "command")?;
                serde_json::to_value(
                    shell_sandbox::sandbox_classify(command)
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "labsList" => {
                let dir = self.labs_dir();
                serde_json::to_value(
                    run_blocking(move || Ok(labs::labs_list_in_dir(&dir)))
                        .await
                        .map_err(to_ngc_err)?,
                )
                .map_err(to_ngc_err)?
            }
            "labGet" => {
                let id = arg_req_str(&raw, &["id", "labId", "lab_id"], "id")?;
                let dir = self.labs_dir();
                let lab = run_blocking(move || labs::lab_get_in_dir(&dir, &id))
                    .await
                    .map_err(to_ngc_err)?;
                serde_json::to_value(lab).map_err(to_ngc_err)?
            }
            other => {
                return Err(NgcErrorInfo::new(
                    NgcErrorCode::NotFound,
                    format!("Unknown kb query operation: {other}"),
                ));
            }
        };
        Ok(query_one(payload_map(data)?))
    }

    async fn mutate(&self, req: MutateRequest, _scope: CallScope) -> NgcResult<MutateResponse> {
        let raw = extract_raw_map(req.arguments.as_ref());
        let raw_owned = raw.clone();
        let op = normalize_branch_op("kb", &req.operation).to_owned();
        let gw_ref = self.gateway.clone();
        let labs_dir = self.labs_dir();

        self.cache
            .run_idempotent("kb", &req, &raw, move || async move {
                let raw = raw_owned;
                let data: Value = match op.as_str() {
                    "activityExport" => {
                        let dest_dir = arg_req_str(&raw, &["destDir", "dest_dir"], "destDir")?;
                        let file_name = arg_req_str(&raw, &["fileName", "file_name"], "fileName")?;
                        let format = arg_str(&raw, &["format"], "json");
                        let overwrite = arg_bool(&raw, &["overwrite"], false);
                        Value::String(
                            activity_feed::activity_export(dest_dir, file_name, format, Some(overwrite))
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "metricsSetInterval" => {
                        let ms = arg_u64(&raw, &["ms"]).unwrap_or(1000);
                        metrics_collector::set_interval_ms(ms);
                        Value::from(metrics_collector::interval_ms())
                    }
                    "alertsSaveRule" => {
                        let rule: AlertRule = deserialize_input(&raw)?;
                        Value::from(alerts::alerts_save_rule(rule).await.map_err(to_ngc_err)?)
                    }
                    "alertsDeleteRule" => {
                        let id = arg_i64(&raw, &["id"])
                            .ok_or_else(|| to_ngc_err("Missing required alert rule `id`"))?;
                        alerts::alerts_delete_rule(id).await.map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "alertsBacktest" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct BacktestArgs {
                            rule: AlertRule,
                            #[serde(alias = "from_ms")]
                            from_ms: i64,
                            #[serde(alias = "to_ms")]
                            to_ms: i64,
                        }
                        let args: BacktestArgs = deserialize_input(&raw)?;
                        serde_json::to_value(
                            alerts::alerts_backtest(args.rule, args.from_ms, args.to_ms)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "selfHealSaveRule" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct HealSaveArgs {
                            id: i64,
                            mode: self_heal::HealMode,
                            threshold: f64,
                            #[serde(alias = "max_per_hour")]
                            max_per_hour: i64,
                            enabled: bool,
                        }
                        let args: HealSaveArgs = deserialize_input(&raw)?;
                        self_heal::self_heal_save_rule(
                            args.id,
                            args.mode,
                            args.threshold,
                            args.max_per_hour,
                            args.enabled,
                        )
                        .await
                        .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "selfHealSetEnabled" => {
                        let on = arg_bool(&raw, &["on", "enabled"], true);
                        self_heal::self_heal_set_enabled(on)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "kbFeedback" => {
                        let solution_id = arg_i64(&raw, &["solutionId", "solution_id"])
                            .ok_or_else(|| to_ngc_err("Missing `solutionId`"))?;
                        let is_like = arg_bool(&raw, &["isLike", "is_like"], true);
                        Value::String(
                            knowledge_bank::kb_feedback(solution_id, is_like)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kbSaveSolution" => {
                        let err_pat = arg_req_str(&raw, &["errorPattern", "error_pattern"], "errorPattern")?;
                        let cat = arg_str(&raw, &["errorCategory", "error_category"], "general");
                        let sol = arg_req_str(&raw, &["solutionText", "solution_text"], "solutionText")?;
                        let root = arg_str(&raw, &["rootCause", "root_cause"], "");
                        Value::from(
                            knowledge_bank::kb_save_solution(err_pat, cat, sol, root)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kbLearn" => {
                        let err_pat = arg_req_str(&raw, &["errorPattern", "error_pattern"], "errorPattern")?;
                        let sol = arg_req_str(&raw, &["solutionText", "solution_text"], "solutionText")?;
                        Value::from(knowledge_bank::kb_learn(err_pat, sol).await.map_err(to_ngc_err)?)
                    }
                    "kbSaveAntiPattern" => {
                        let err_pat = arg_req_str(&raw, &["errorPattern", "error_pattern"], "errorPattern")?;
                        let bad = arg_req_str(&raw, &["badSuggestion", "bad_suggestion"], "badSuggestion")?;
                        let reason = arg_str(&raw, &["reason"], "");
                        Value::from(
                            knowledge_bank::kb_save_anti_pattern(err_pat, bad, reason)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kbMemoryAdd" => {
                        let mem_type = arg_str(&raw, &["memoryType", "memory_type", "type"], "preference");
                        let content = arg_req_str(&raw, &["content"], "content")?;
                        Value::String(
                            knowledge_bank::add_memory(mem_type, content)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kbMemoryUpdate" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        let content = arg_req_str(&raw, &["content"], "content")?;
                        Value::String(
                            knowledge_bank::update_memory(id, content)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                    }
                    "kbMemoryDelete" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        Value::String(knowledge_bank::delete_memory(id).await.map_err(to_ngc_err)?)
                    }
                    "aiChat" => {
                        let request: AiChatRequest = deserialize_input(&raw)?;
                        Value::String(ai_chat::ai_chat(request).await.map_err(to_ngc_err)?)
                    }
                    "aiConversationCreate" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        let title = arg_str(&raw, &["title"], "New Chat");
                        ai_chat::ai_chat_create_conversation(id, title)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "aiConversationRename" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        let title = arg_req_str(&raw, &["title"], "title")?;
                        ai_chat::ai_chat_rename_conversation(id, title)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "aiConversationDelete" => {
                        let id = arg_req_str(&raw, &["id"], "id")?;
                        ai_chat::ai_chat_delete_conversation(id)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "aiSaveMessage" => {
                        #[derive(serde::Deserialize)]
                        #[serde(rename_all = "camelCase")]
                        struct SaveMsgArgs {
                            message: AiChatHistoryMessage,
                            #[serde(default, alias = "conversation_id")]
                            conversation_id: Option<String>,
                        }
                        let args: SaveMsgArgs = deserialize_input(&raw)?;
                        ai_chat::ai_chat_save_message(args.message, args.conversation_id)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "aiClearHistory" => {
                        let cid = arg_opt_str(&raw, &["conversationId", "conversation_id"])
                            .map(str::to_owned);
                        ai_chat::ai_chat_clear_history(cid)
                            .await
                            .map_err(to_ngc_err)?;
                        Value::Bool(true)
                    }
                    "aiHeadlessChat" => {
                        let req_chat: HeadlessChatRequest = deserialize_input(&raw)?;
                        let outcome = agent_loop::run_headless_agent_detailed(req_chat)
                            .await
                            .map_err(to_ngc_err)?;
                        serde_json::to_value(outcome).map_err(to_ngc_err)?
                    }
                    "sandboxExecute" => {
                        let command = arg_req_str(&raw, &["command"], "command")?;
                        serde_json::to_value(
                            shell_sandbox::sandbox_execute(command)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "sandboxExecuteApproved" => {
                        let command = arg_req_str(&raw, &["command"], "command")?;
                        serde_json::to_value(
                            shell_sandbox::sandbox_execute_approved(command)
                                .await
                                .map_err(to_ngc_err)?,
                        )
                        .map_err(to_ngc_err)?
                    }
                    "labVerifyStep" => {
                        let lab_id = arg_req_str(&raw, &["labId", "lab_id", "id"], "labId")?;
                        let step_id = arg_req_str(&raw, &["stepId", "step_id"], "stepId")?;
                        let res = labs::lab_verify_step_in_dir_with_gateway(
                            &labs_dir,
                            &lab_id,
                            &step_id,
                            gw_ref.try_resolve(),
                        )
                        .await
                        .map_err(to_ngc_err)?;
                        serde_json::to_value(res).map_err(to_ngc_err)?
                    }
                    "labReset" => {
                        let lab_id = arg_req_str(&raw, &["labId", "lab_id", "id"], "labId")?;
                        let res = run_blocking(move || labs::lab_reset_in_dir(&labs_dir, &lab_id))
                            .await
                            .map_err(to_ngc_err)?;
                        serde_json::to_value(res).map_err(to_ngc_err)?
                    }
                    other => {
                        return Err(NgcErrorInfo::new(
                            NgcErrorCode::NotFound,
                            format!("Unknown kb mutation operation: {other}"),
                        ));
                    }
                };
                payload_map(data)
            })
            .await
    }

    async fn subscribe(&self, req: SubscribeRequest, scope: CallScope) -> NgcResult<BoxStream<Event>> {
        if normalize_branch_op("kb", &req.operation) != "metricsAndAlerts" {
            return Err(NgcErrorInfo::new(
                NgcErrorCode::NotFound,
                format!("Unknown kb subscription: {}", req.operation),
            ));
        }
        let topics = resolve_topics(
            req.arguments.as_ref(),
            &["metrics.sample", "alert.fired"],
        );
        let init = Some(("metrics.status", json!({ "writing": metrics_store::is_writing() })));
        Ok(subscribe_sse_topics(topics, scope.cancel, init))
    }
}
