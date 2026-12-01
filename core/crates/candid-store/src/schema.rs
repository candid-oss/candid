//! Timeline database v16. Older roots upgrade transactionally through schema_upgrade.

pub const SCHEMA_VERSION: i64 = 17;
pub const LAYOUT: &str = "timeline-root/1";

pub struct Kind {
    pub kind: &'static str,
    pub layer: &'static str,
    pub is_span: bool,
    pub description: &'static str,
    pub required: &'static [&'static str],
}

/// §4.3. A new kind needs a row here, a payload check, tests, and a schema version bump.
pub const KINDS: &[Kind] = &[
    Kind { kind: "app.focus", layer: "evidence", is_span: true, description: "应用前台时段", required: &[] },
    Kind { kind: "window.focus", layer: "evidence", is_span: true, description: "窗口前台时段", required: &[] },
    Kind { kind: "screen.text", layer: "evidence", is_span: false, description: "屏幕文字观察", required: &[] },
    Kind { kind: "screen.shot", layer: "evidence", is_span: false, description: "屏幕截图", required: &[] },
    Kind { kind: "marker", layer: "evidence", is_span: false, description: "手动或系统标记", required: &[] },
    Kind { kind: "system.state", layer: "evidence", is_span: false, description: "电源、睡眠、锁屏等状态", required: &["change"] },
    Kind { kind: "coverage.gap", layer: "evidence", is_span: true, description: "没有记录的时段", required: &["reason_code"] },
    Kind { kind: "audio.recording", layer: "evidence", is_span: true, description: "录音", required: &[] },
    Kind { kind: "image.capture", layer: "evidence", is_span: false, description: "拍摄或导入的图片", required: &[] },
    Kind { kind: "speech.segment", layer: "perception", is_span: true, description: "语音转写段", required: &["recording_event_id"] },
    Kind { kind: "image.text", layer: "perception", is_span: false, description: "图片文字（AX、OCR、VLM）", required: &["image_event_id"] },
    Kind { kind: "calendar.event", layer: "evidence", is_span: true, description: "日历事件", required: &["calendar_id"] },
    Kind { kind: "reminder.item", layer: "evidence", is_span: false, description: "提醒事项", required: &["list_name"] },
    Kind { kind: "mail.message", layer: "evidence", is_span: false, description: "邮件", required: &["direction"] },
    Kind { kind: "ai.prompt", layer: "evidence", is_span: false, description: "用户发给 AI 的消息", required: &["agent", "session_ref", "message_ref", "origin"] },
    Kind { kind: "ai.work", layer: "evidence", is_span: true, description: "AI 工作摘要", required: &["agent", "session_ref", "prompt_event_id", "status"] },
    Kind { kind: "ai.turn", layer: "evidence", is_span: false, description: "AI 对话消息", required: &["role"] },
    Kind { kind: "note", layer: "evidence", is_span: false, description: "手写笔记或固定的查询结果", required: &[] },
    // v4: registered for the browser-history connector; its import stays disabled (agent-platform-v1 §2.0).
    Kind { kind: "browser.visit", layer: "evidence", is_span: false, description: "浏览器访问记录", required: &["browser", "visit_count"] },
    Kind { kind: "project.file_change", layer: "evidence", is_span: false, description: "项目文件变化", required: &["relative_path", "operation", "root_identity"] },
];

pub const SOURCE_KINDS: &[&str] = &["mac.desktop", "mac.microphone", "mac.system_audio", "mac.region", "media.import", "device.pendant", "phone.android", "calendar.system", "reminders.system", "mail.imap", "mail.gmail", "mail.apple", "browser.history", "ai.codex", "ai.claude_code", "agent.transcript", "mcp.remote", "manual", "project.folder"];

pub const DDL: &str = r#"CREATE TABLE sources (
  source_id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN ('mac.desktop','mac.microphone','mac.system_audio','mac.region','media.import',
    'device.pendant','phone.android','calendar.system','reminders.system',
    'mail.imap','mail.gmail','mail.apple','browser.history','ai.codex','ai.claude_code','agent.transcript','mcp.remote','manual','project.folder')),
  display_name TEXT NOT NULL,
  device_id TEXT, account_ref TEXT, secret_ref TEXT,
  config_json TEXT NOT NULL DEFAULT '{}',
  policy_json TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('active','paused','error','revoked')),
  last_sync_ms INTEGER, last_error TEXT,
  created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX sources_agent ON sources(json_extract(policy_json,'$.agent')) WHERE kind='agent.transcript';

CREATE TABLE source_cursors (
  source_id TEXT NOT NULL REFERENCES sources(source_id) ON DELETE CASCADE,
  stream TEXT NOT NULL, cursor TEXT NOT NULL, updated_ms INTEGER NOT NULL,
  PRIMARY KEY (source_id, stream)
) STRICT;

CREATE TABLE event_kinds (
  kind TEXT PRIMARY KEY,
  layer TEXT NOT NULL CHECK (layer IN ('evidence','perception')),
  is_span INTEGER NOT NULL,
  payload_version INTEGER NOT NULL,
  description TEXT NOT NULL
) STRICT;

CREATE TABLE threads (
  thread_id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL REFERENCES sources(source_id),
  source_key TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('ai_session','agent_session','mail_thread','meeting','recording','calendar_series','chat')),
  title TEXT, started_ms INTEGER, ended_ms INTEGER,
  participants_json TEXT NOT NULL DEFAULT '[]',
  payload_json TEXT NOT NULL DEFAULT '{}',
  UNIQUE (source_id, source_key)
) STRICT;
CREATE INDEX threads_time ON threads(started_ms);

CREATE TABLE events (
  event_id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL REFERENCES sources(source_id),
  source_key TEXT NOT NULL,
  kind TEXT NOT NULL REFERENCES event_kinds(kind),
  start_ms INTEGER,
  end_ms INTEGER CHECK (end_ms IS NULL OR start_ms IS NULL OR end_ms >= start_ms),
  tz_offset_min INTEGER,
  time_basis TEXT NOT NULL CHECK (time_basis IN ('observed','source','imported','estimated')),
  time_uncertainty_ms INTEGER,
  app_bundle_id TEXT, app_name TEXT, title TEXT, url TEXT,
  thread_id TEXT REFERENCES threads(thread_id),
  parent_event_id TEXT REFERENCES events(event_id),
  actor TEXT NOT NULL DEFAULT 'self' CHECK (actor IN ('self','other','agent','system','unknown')),
  sensitivity TEXT NOT NULL DEFAULT 'normal' CHECK (sensitivity IN ('normal','sensitive','protected')),
  payload_version INTEGER NOT NULL,
  payload_json TEXT NOT NULL,
  ingest_seq INTEGER NOT NULL UNIQUE,
  ingested_ms INTEGER NOT NULL,
  UNIQUE (source_id, source_key)
) STRICT;
CREATE INDEX events_time   ON events(start_ms, event_id);
CREATE INDEX events_app    ON events(app_bundle_id, start_ms) WHERE app_bundle_id IS NOT NULL;
CREATE INDEX events_kind   ON events(kind, start_ms);
CREATE INDEX events_thread ON events(thread_id, start_ms) WHERE thread_id IS NOT NULL;
CREATE INDEX events_source ON events(source_id, start_ms);
CREATE INDEX events_parent ON events(parent_event_id) WHERE parent_event_id IS NOT NULL;

CREATE TABLE ingest_conflicts (
  source_id TEXT NOT NULL, source_key TEXT NOT NULL,
  existing_event_id TEXT NOT NULL, incoming_json TEXT NOT NULL,
  detected_ms INTEGER NOT NULL, resolved_ms INTEGER, resolution TEXT,
  PRIMARY KEY (source_id, source_key, detected_ms)
) STRICT;

CREATE TABLE blobs (
  sha256 TEXT PRIMARY KEY,
  byte_count INTEGER NOT NULL,
  mime_type TEXT NOT NULL,
  rel_path TEXT NOT NULL UNIQUE,
  pixel_w INTEGER, pixel_h INTEGER, duration_ms INTEGER,
  created_ms INTEGER NOT NULL,
  verified_ms INTEGER
) STRICT;

CREATE TABLE event_blobs (
  event_id TEXT NOT NULL REFERENCES events(event_id) ON DELETE CASCADE,
  sha256 TEXT NOT NULL REFERENCES blobs(sha256),
  role TEXT NOT NULL CHECK (role IN ('original','preview','derived')),
  PRIMARY KEY (event_id, sha256, role)
) STRICT;
CREATE INDEX event_blobs_sha ON event_blobs(sha256);

CREATE TABLE text_chunks (
  chunk_id INTEGER PRIMARY KEY,
  chunk_hash TEXT NOT NULL UNIQUE,
  text TEXT NOT NULL,
  char_count INTEGER NOT NULL,
  lang TEXT,
  first_seen_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE event_text (
  event_id TEXT NOT NULL REFERENCES events(event_id) ON DELETE CASCADE,
  field TEXT NOT NULL CHECK (field IN ('prompt','body','selection','title','transcript','ocr','vlm','message','subject','note','quoted')),
  ord INTEGER NOT NULL,
  chunk_id INTEGER NOT NULL REFERENCES text_chunks(chunk_id),
  visible INTEGER CHECK (visible IN (0,1)),
  focus_distance INTEGER,
  is_new INTEGER NOT NULL CHECK (is_new IN (0,1)),
  char_start INTEGER,
  PRIMARY KEY (event_id, field, ord)
) STRICT;
CREATE INDEX event_text_chunk ON event_text(chunk_id);

CREATE VIRTUAL TABLE text_fts USING fts5(text, content='text_chunks', content_rowid='chunk_id', tokenize='trigram');
CREATE VIRTUAL TABLE meta_fts USING fts5(title, app_name, url, content='', tokenize='trigram');

CREATE TABLE episodes (
  episode_id TEXT NOT NULL, rev INTEGER NOT NULL,
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
  title TEXT, summary TEXT,
  kind TEXT NOT NULL CHECK (kind IN ('activity','meeting','conversation','focus','break','mixed')),
  status TEXT NOT NULL CHECK (status IN ('draft','confirmed','edited','rejected','superseded')),
  producer TEXT NOT NULL, model_ref TEXT, prompt_version TEXT, confidence REAL,
  created_ms INTEGER NOT NULL,
  PRIMARY KEY (episode_id, rev)
) STRICT;
CREATE INDEX episodes_time ON episodes(start_ms) WHERE status NOT IN ('rejected','superseded');

CREATE TABLE episode_evidence (
  episode_id TEXT NOT NULL, rev INTEGER NOT NULL,
  event_id TEXT NOT NULL REFERENCES events(event_id) ON DELETE CASCADE,
  role TEXT NOT NULL CHECK (role IN ('primary','supporting','context')),
  selector_json TEXT,
  PRIMARY KEY (episode_id, rev, event_id),
  FOREIGN KEY (episode_id, rev) REFERENCES episodes(episode_id, rev) ON DELETE CASCADE
) STRICT;

CREATE TABLE memories (
  memory_id TEXT NOT NULL, rev INTEGER NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('fact','preference','judgment','commitment','person','project','decision','question','reference')),
  text TEXT NOT NULL,
  valid_from_ms INTEGER, valid_to_ms INTEGER,
  status TEXT NOT NULL CHECK (status IN ('candidate','confirmed','edited','rejected','expired','superseded')),
  producer TEXT NOT NULL, model_ref TEXT, prompt_version TEXT, confidence REAL,
  created_ms INTEGER NOT NULL,
  PRIMARY KEY (memory_id, rev)
) STRICT;

CREATE TABLE memory_sources (
  memory_id TEXT NOT NULL, rev INTEGER NOT NULL,
  ref_type TEXT NOT NULL CHECK (ref_type IN ('event','episode')),
  ref_id TEXT NOT NULL, ref_rev INTEGER, selector_json TEXT,
  PRIMARY KEY (memory_id, rev, ref_type, ref_id),
  FOREIGN KEY (memory_id, rev) REFERENCES memories(memory_id, rev) ON DELETE CASCADE
) STRICT;

CREATE TABLE corrections (
  correction_id TEXT PRIMARY KEY,
  target_type TEXT NOT NULL CHECK (target_type IN ('episode','memory','event_label','speaker','digest','entity')),
  target_id TEXT NOT NULL,
  action TEXT NOT NULL CHECK (action IN ('rename','edit_text','merge','split','reject','confirm','relabel')),
  value_json TEXT NOT NULL,
  created_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE digests (
  digest_id TEXT NOT NULL, rev INTEGER NOT NULL,
  level TEXT NOT NULL CHECK (level IN ('hour','day','week')),
  start_ms INTEGER NOT NULL, end_ms INTEGER NOT NULL,
  body_json TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('draft','confirmed','edited','rejected','superseded')),
  producer TEXT NOT NULL, model_ref TEXT, prompt_version TEXT,
  run_id TEXT,
  created_ms INTEGER NOT NULL,
  PRIMARY KEY (digest_id, rev)
) STRICT;
CREATE INDEX digests_time ON digests(level, start_ms) WHERE status NOT IN ('rejected','superseded');

CREATE TABLE entities (
  entity_id TEXT PRIMARY KEY,
  kind TEXT NOT NULL CHECK (kind IN ('person','project','org','place','site','app','topic')),
  name TEXT NOT NULL,
  status TEXT NOT NULL CHECK (status IN ('candidate','confirmed','merged','rejected')),
  merged_into TEXT REFERENCES entities(entity_id),
  created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE entity_aliases (
  entity_id TEXT NOT NULL REFERENCES entities(entity_id) ON DELETE CASCADE,
  alias TEXT NOT NULL,
  alias_kind TEXT NOT NULL CHECK (alias_kind IN ('name','email','handle','domain','bundle','voice','other')),
  source TEXT NOT NULL CHECK (source IN ('rule','model','user')),
  PRIMARY KEY (entity_id, alias, alias_kind)
) STRICT;
CREATE INDEX entity_aliases_lookup ON entity_aliases(alias_kind, alias);

CREATE TABLE entity_mentions (
  entity_id TEXT NOT NULL REFERENCES entities(entity_id) ON DELETE CASCADE,
  ref_type TEXT NOT NULL CHECK (ref_type IN ('event','episode')),
  ref_id TEXT NOT NULL, ref_rev INTEGER,
  selector_json TEXT,
  producer TEXT NOT NULL, confidence REAL,
  PRIMARY KEY (entity_id, ref_type, ref_id)
) STRICT;
CREATE INDEX entity_mentions_ref ON entity_mentions(ref_type, ref_id);

CREATE TABLE ai_providers (
  provider_id TEXT PRIMARY KEY, name TEXT NOT NULL,
  api TEXT NOT NULL CHECK (api IN ('openai-chat','openai-responses','anthropic-messages','gemini','ollama','other')),
  base_url TEXT NOT NULL, secret_ref TEXT,
  destination TEXT NOT NULL CHECK (destination IN ('on_device','self_hosted','cloud')),
  enabled INTEGER NOT NULL,
  headers_json TEXT NOT NULL DEFAULT '{}',
  created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
) STRICT;

CREATE TABLE ai_models (
  provider_id TEXT NOT NULL REFERENCES ai_providers(provider_id) ON DELETE CASCADE,
  model_id TEXT NOT NULL, display_name TEXT,
  context_window INTEGER, max_output INTEGER,
  modalities_json TEXT NOT NULL DEFAULT '["text"]',
  supports_tools INTEGER, supports_json_schema INTEGER,
  cost_json TEXT, probed_ms INTEGER,
  PRIMARY KEY (provider_id, model_id)
) STRICT;

CREATE TABLE ai_roles (
  role TEXT PRIMARY KEY,
  provider_id TEXT, model_id TEXT,
  fallback_json TEXT NOT NULL DEFAULT '[]',
  limits_json TEXT NOT NULL DEFAULT '{}',
  FOREIGN KEY (provider_id, model_id) REFERENCES ai_models(provider_id, model_id)
) STRICT;

CREATE TABLE ai_calls (
  call_id TEXT PRIMARY KEY,
  started_ms INTEGER NOT NULL, ended_ms INTEGER,
  feature TEXT NOT NULL,
  client TEXT NOT NULL CHECK (client IN ('app','pi','worker')),
  run_id TEXT,
  provider_id TEXT NOT NULL, model_id TEXT NOT NULL,
  destination TEXT NOT NULL,
  input_tokens INTEGER, output_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER,
  cost REAL, currency TEXT,
  cost_source TEXT CHECK (cost_source IN ('provider','estimated','unknown')),
  latency_ms INTEGER,
  status TEXT NOT NULL CHECK (status IN ('ok','error','cancelled','timeout')),
  error_code TEXT,
  request_bytes INTEGER, response_bytes INTEGER
) STRICT;
CREATE INDEX ai_calls_time    ON ai_calls(started_ms);
CREATE INDEX ai_calls_feature ON ai_calls(feature, started_ms);
CREATE INDEX ai_calls_model   ON ai_calls(provider_id, model_id, started_ms);

CREATE TABLE clients (
  client_id TEXT PRIMARY KEY, name TEXT NOT NULL,
  transport TEXT NOT NULL CHECK (transport IN ('mcp','http','cli','internal')),
  token_hash TEXT, scope_json TEXT NOT NULL,
  created_ms INTEGER NOT NULL, revoked_ms INTEGER
) STRICT;

CREATE TABLE access_log (
  log_id TEXT PRIMARY KEY, at_ms INTEGER NOT NULL,
  client_id TEXT NOT NULL REFERENCES clients(client_id),
  tool TEXT NOT NULL, params_json TEXT NOT NULL,
  result_count INTEGER, result_bytes INTEGER, duration_ms INTEGER,
  denied TEXT
) STRICT;
CREATE INDEX access_log_time ON access_log(at_ms);

CREATE TABLE proposals (
  proposal_id TEXT PRIMARY KEY,
  client_id TEXT NOT NULL REFERENCES clients(client_id),
  kind TEXT NOT NULL, payload_json TEXT NOT NULL,
  evidence_json TEXT NOT NULL DEFAULT '[]',
  status TEXT NOT NULL CHECK (status IN ('pending','approved','rejected','executed','failed','expired')),
  created_ms INTEGER NOT NULL, decided_ms INTEGER, executed_ms INTEGER, result_json TEXT
) STRICT;

CREATE TABLE jobs (
  job_id TEXT PRIMARY KEY, kind TEXT NOT NULL,
  input_ref TEXT NOT NULL, config_version TEXT NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','running','done','failed','cancelled')),
  attempts INTEGER NOT NULL DEFAULT 0,
  next_run_ms INTEGER, lease_until_ms INTEGER,
  error_code TEXT, output_ref TEXT,
  created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL,
  feature TEXT,
  cpu_ms INTEGER, wall_ms INTEGER,
  power_state TEXT CHECK (power_state IN ('ac','battery','unknown')),
  manual INTEGER NOT NULL DEFAULT 0,
  UNIQUE (kind, input_ref, config_version)
) STRICT;
CREATE INDEX jobs_updated ON jobs(updated_ms);

CREATE TABLE changes (
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  at_ms INTEGER NOT NULL,
  entity TEXT NOT NULL, entity_id TEXT NOT NULL,
  op TEXT NOT NULL CHECK (op IN ('insert','update','delete'))
) STRICT;

CREATE TABLE tombstones (
  entity TEXT NOT NULL, entity_id TEXT NOT NULL,
  deleted_ms INTEGER NOT NULL,
  reason TEXT NOT NULL CHECK (reason IN ('user','retention','source_revoked','import_rollback','superseded','source_deleted')),
  PRIMARY KEY (entity, entity_id)
) STRICT;

CREATE TABLE agent_event_revisions (
  event_id TEXT NOT NULL REFERENCES events(event_id) ON DELETE CASCADE,
  revision INTEGER NOT NULL, event_json TEXT NOT NULL, created_ms INTEGER NOT NULL,
  PRIMARY KEY(event_id,revision)
) STRICT;

CREATE TABLE store_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;"#;

// Blocks are derived. Evidence edges remain as invalidation keys even after a raw event is deleted.
pub(crate) const CONTEXT_BLOCK_DDL: &str = r#"
CREATE TABLE blocks (
  block_id TEXT PRIMARY KEY CHECK (block_id GLOB 'block:*'),
  day_ms INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  last_rev INTEGER NOT NULL CHECK (last_rev >= 0),
  current_rev INTEGER,
  CHECK (end_ms > start_ms AND end_ms - start_ms <= 3600000),
  FOREIGN KEY(block_id,current_rev) REFERENCES block_revisions(block_id,rev) DEFERRABLE INITIALLY DEFERRED
) STRICT;
CREATE INDEX blocks_day ON blocks(day_ms,start_ms) WHERE current_rev IS NOT NULL;
CREATE INDEX blocks_partition ON blocks(start_ms,end_ms) WHERE current_rev IS NOT NULL;

CREATE TABLE block_revisions (
  block_id TEXT NOT NULL REFERENCES blocks(block_id) ON DELETE CASCADE,
  rev INTEGER NOT NULL CHECK (rev > 0),
  created_ms INTEGER NOT NULL,
  input_key TEXT NOT NULL,
  draft_json TEXT CHECK (draft_json IS NULL OR json_valid(draft_json)),
  reading_json TEXT CHECK (reading_json IS NULL OR json_valid(reading_json)),
  model_key TEXT,
  invalidated INTEGER NOT NULL DEFAULT 0 CHECK (invalidated IN (0,1)),
  PRIMARY KEY(block_id,rev)
) STRICT;

CREATE TABLE block_evidence (
  block_id TEXT NOT NULL,
  rev INTEGER NOT NULL,
  ord INTEGER NOT NULL,
  event_id TEXT NOT NULL,
  object_kind TEXT NOT NULL,
  object_id TEXT NOT NULL,
  PRIMARY KEY(block_id,rev,ord,event_id),
  FOREIGN KEY(block_id,rev) REFERENCES block_revisions(block_id,rev) ON DELETE CASCADE
) STRICT;
CREATE INDEX block_evidence_event ON block_evidence(event_id,block_id,rev);
CREATE INDEX block_evidence_object ON block_evidence(object_kind,object_id,block_id,rev);
CREATE TABLE block_model_owners (
  event_id TEXT NOT NULL,
  fingerprint TEXT NOT NULL,
  lane TEXT NOT NULL CHECK (lane IN ('legacy','context')),
  PRIMARY KEY(event_id,fingerprint)
) STRICT;
CREATE TABLE block_dirty (
  day_ms INTEGER PRIMARY KEY,
  first_ms INTEGER NOT NULL,
  last_ms INTEGER NOT NULL
) STRICT;

CREATE TRIGGER blocks_partition_update BEFORE UPDATE OF current_rev, start_ms, end_ms ON blocks
WHEN NEW.current_rev IS NOT NULL AND EXISTS (
   SELECT 1 FROM blocks b WHERE b.current_rev IS NOT NULL AND b.block_id<>NEW.block_id
     AND b.start_ms<NEW.end_ms AND b.end_ms>NEW.start_ms
) BEGIN SELECT RAISE(ABORT,'overlapping context blocks'); END;
CREATE TRIGGER blocks_partition_insert BEFORE INSERT ON blocks
WHEN NEW.current_rev IS NOT NULL AND EXISTS (
   SELECT 1 FROM blocks b WHERE b.current_rev IS NOT NULL
     AND b.start_ms<NEW.end_ms AND b.end_ms>NEW.start_ms
) BEGIN SELECT RAISE(ABORT,'overlapping context blocks'); END;
"#;

pub(crate) fn install_context_blocks(db: &crate::db::Db) -> crate::Result<()> {
    db.script(CONTEXT_BLOCK_DDL)?;
    // SQLite's remainder has the sign of its left operand. Floor to the same UTC shard as Rust.
    let day = |at: &str| format!("({at}-(({at}%86400000)+86400000)%86400000)");
    let enqueue = |start: &str, end: &str, use_span: &str| {
        let first = day(start);
        let last = day(&format!("CASE WHEN {use_span} AND {end}>{start} THEN {end}-1 ELSE {start} END"));
        format!("INSERT INTO block_dirty(day_ms,first_ms,last_ms)
          SELECT d,MAX(d,{start}),MIN(d+86400000,CASE WHEN {use_span} THEN MAX({start}+1,COALESCE({end},{start})) ELSE {start}+1 END)
          FROM (WITH RECURSIVE days(d) AS (
            SELECT {first} WHERE {start} IS NOT NULL AND {start} BETWEEN -62135596800000 AND 253402300799999
            UNION ALL SELECT d+86400000 FROM days WHERE d<{last}) SELECT d FROM days) WHERE 1
          ON CONFLICT(day_ms) DO UPDATE SET first_ms=MIN(first_ms,excluded.first_ms),last_ms=MAX(last_ms,excluded.last_ms);")
    };
    let relevant = "('app.focus','window.focus','screen.text','mail.message','ai.prompt','ai.turn','speech.segment','calendar.event','project.file_change','coverage.gap','system.state')";
    let event_change = |row: &str| enqueue(
        &format!("CASE WHEN {row}.kind IN {relevant} AND {row}.time_basis<>'imported' THEN {row}.start_ms END"),
        &format!("{row}.end_ms"), &format!("{row}.kind IN ('app.focus','window.focus','speech.segment','coverage.gap')"));

    // Invalidation happens even with background processing suspended. Reverse keys stay available to I1b.
    let invalidate = |selection: &str| format!(
        "UPDATE block_revisions SET draft_json=NULL,reading_json=NULL,invalidated=1
          WHERE (block_id,rev) IN ({selection}) AND invalidated=0;");
    let existing = "SELECT block_id,rev FROM block_evidence WHERE event_id=OLD.event_id";
    let old_blocks_dirty = |selection: &str| format!(
        "INSERT INTO block_dirty SELECT day_ms,MIN(start_ms),MAX(end_ms)
           FROM blocks WHERE block_id IN (SELECT block_id FROM ({selection})) AND current_rev IS NOT NULL
           GROUP BY day_ms
         ON CONFLICT(day_ms) DO UPDATE SET first_ms=MIN(first_ms,excluded.first_ms),last_ms=MAX(last_ms,excluded.last_ms);");
    db.script(&format!("CREATE TRIGGER block_event_insert AFTER INSERT ON events
      WHEN NEW.kind IN {relevant} AND NEW.time_basis<>'imported' BEGIN {} END;
      CREATE TRIGGER block_event_update AFTER UPDATE OF start_ms,end_ms,time_basis,time_uncertainty_ms,actor,sensitivity,payload_json,title,url ON events
      WHEN OLD.start_ms IS NOT NEW.start_ms OR OLD.end_ms IS NOT NEW.end_ms OR OLD.time_basis IS NOT NEW.time_basis
        OR OLD.time_uncertainty_ms IS NOT NEW.time_uncertainty_ms OR OLD.actor IS NOT NEW.actor OR OLD.sensitivity IS NOT NEW.sensitivity
        OR OLD.payload_json IS NOT NEW.payload_json OR OLD.title IS NOT NEW.title OR OLD.url IS NOT NEW.url BEGIN
         {} {} {} {} END;
      CREATE TRIGGER block_event_delete BEFORE DELETE ON events BEGIN {} {} {} END;",
      event_change("NEW"), old_blocks_dirty(existing), invalidate(existing), event_change("OLD"),
      event_change("NEW"), old_blocks_dirty(existing), invalidate(existing), event_change("OLD")))?;
    let source_events = "SELECT be.block_id,be.rev FROM block_evidence be JOIN events e ON e.event_id=be.event_id WHERE e.source_id=OLD.source_id";
    db.script(&format!("CREATE TRIGGER block_source_update AFTER UPDATE OF status,policy_json ON sources
      WHEN (OLD.status='revoked')<>(NEW.status='revoked') OR OLD.policy_json IS NOT NEW.policy_json BEGIN
      {} {}
      INSERT INTO block_dirty(day_ms,first_ms,last_ms)
        SELECT d,d,d+86400000 FROM (SELECT DISTINCT start_ms-((start_ms%86400000)+86400000)%86400000 AS d
          FROM events WHERE source_id=NEW.source_id AND start_ms BETWEEN -62135596800000 AND 253402300799999)
        WHERE NEW.status<>'revoked'
        ON CONFLICT(day_ms) DO UPDATE SET first_ms=excluded.first_ms,last_ms=excluded.last_ms;
      END;",
      old_blocks_dirty(source_events), invalidate(source_events)))?;
    for (table,key,start,columns,kind,links) in [
        ("messages","message_id","sent_ms","sent_ms,text,actor,sender","message","message_sources"),
        ("excerpts","excerpt_id","start_ms","start_ms,end_ms,title,url,text","excerpt","excerpt_sources"),
    ] {
        let new_range = enqueue(&format!("NEW.{start}"), "NULL", "0");
        let old_range = enqueue(&format!("OLD.{start}"), "NULL", "0");
        let affected = |row:&str| format!("SELECT block_id,rev FROM block_evidence WHERE object_id={row}.{key} AND object_kind='{kind}'");
        db.script(&format!("CREATE TRIGGER block_{table}_insert AFTER INSERT ON {table} BEGIN {new_range} END;
           CREATE TRIGGER block_{table}_update AFTER UPDATE OF {columns} ON {table} BEGIN {old_range} {new_range} {} {} END;
           CREATE TRIGGER block_{table}_delete BEFORE DELETE ON {table} BEGIN {old_range} {} {} END;
           CREATE TRIGGER block_{links}_insert AFTER INSERT ON {links} BEGIN {} {} END;
           CREATE TRIGGER block_{links}_delete BEFORE DELETE ON {links} BEGIN {} {} END;",
           old_blocks_dirty(&affected("OLD")), invalidate(&affected("OLD")),
           old_blocks_dirty(&affected("OLD")), invalidate(&affected("OLD")),
           old_blocks_dirty(&affected("NEW")), invalidate(&affected("NEW")),
           old_blocks_dirty(&affected("OLD")), invalidate(&affected("OLD"))))?;
    }
    for (action,row) in [("INSERT","NEW"),("UPDATE","NEW"),("DELETE","OLD")] {
        let affected=format!("SELECT block_id,rev FROM block_evidence WHERE event_id={row}.event_id");
        db.script(&format!("CREATE TRIGGER block_event_text_{action} AFTER {action} ON event_text BEGIN {} {} END;",
          old_blocks_dirty(&affected),invalidate(&affected)))?;
    }
    Ok(())
}

pub const DEFAULT_META: &[(&str, &str)] = &[
    ("ingest_seq_next", "1"),
    ("blocks.backfill/1", "seeded"),
    ("access_log_params", "full"), // "full" | "redacted_q": keep or drop search keywords in params_json
    ("rank_weights", r#"{"visible":1.2,"near_focus":1.2,"is_new":1.3,"recency_half_life_days":14}"#),
];

pub fn kind(name: &str) -> Option<&'static Kind> {
    KINDS.iter().find(|k| k.kind == name)
}

pub(crate) fn create(db: &crate::db::Db) -> crate::Result<()> {
    use crate::db::{boolean, int, text};
    db.transaction(|| {
        db.script(DDL)?;
        db.script(crate::durable::DDL)?;
        crate::performance::install(db)?;
        crate::performance::install_media_projection(db)?;
        db.script(crate::agents::CHECKPOINT_DDL)?;
        db.script(crate::curated::DDL)?;
        db.script(crate::ai_conversations::DDL)?;
        install_context_blocks(db)?;
        install_memory(db)?;
        for k in KINDS {
            db.execute(
                "INSERT INTO event_kinds(kind,layer,is_span,payload_version,description) VALUES(?,?,?,?,?)",
                &[text(k.kind), text(k.layer), boolean(k.is_span), int(1), text(k.description)],
            )?;
        }
        for (k, v) in DEFAULT_META {
            db.execute("INSERT INTO store_meta(key,value) VALUES(?,?)", &[text(*k), text(*v)])?;
        }
        db.execute(&format!("PRAGMA user_version={SCHEMA_VERSION}"), &[])?;
        Ok(())
    })
}

pub(crate) fn install_memory(db: &crate::db::Db) -> crate::Result<()> {
    db.script(r#"
CREATE TABLE memory_heads(
 kind TEXT NOT NULL, id TEXT NOT NULL, revision INTEGER NOT NULL,
 pinned INTEGER NOT NULL DEFAULT 0, denied INTEGER NOT NULL DEFAULT 0, audience TEXT,
 PRIMARY KEY(kind,id)
) STRICT;
CREATE TABLE memory_revisions(
 kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,at_ms INTEGER NOT NULL,
 body TEXT,file_hash TEXT, audience TEXT NOT NULL, unavailable INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(kind,id,revision)
) STRICT;
CREATE TABLE memory_inputs(
 kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,event_id TEXT NOT NULL,
 PRIMARY KEY(kind,id,revision,event_id)
) STRICT;
CREATE INDEX memory_input_event ON memory_inputs(event_id,kind,id,revision);
CREATE TABLE memory_blocks(
 kind TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,block_id TEXT NOT NULL,block_rev INTEGER NOT NULL,
 PRIMARY KEY(kind,id,revision,block_id,block_rev)
) STRICT;
CREATE INDEX memory_block_source ON memory_blocks(block_id,block_rev,kind,id,revision);
CREATE TABLE memory_runs(
 run_id TEXT PRIMARY KEY,client_id TEXT NOT NULL,input_key TEXT NOT NULL UNIQUE,
 attempt INTEGER NOT NULL,lease_until INTEGER NOT NULL,state TEXT NOT NULL,
 authorization TEXT NOT NULL,plan TEXT NOT NULL,staged TEXT NOT NULL DEFAULT '[]',
 finish_key TEXT,receipt TEXT
) STRICT;
CREATE TABLE memory_run_inputs(
 run_id TEXT NOT NULL REFERENCES memory_runs(run_id) ON DELETE CASCADE,event_id TEXT NOT NULL,
 PRIMARY KEY(run_id,event_id)
) STRICT;
CREATE INDEX memory_run_input_event ON memory_run_inputs(event_id,run_id);
CREATE TABLE memory_notes(
 id TEXT PRIMARY KEY,target TEXT,kind TEXT NOT NULL,content TEXT NOT NULL,
 via TEXT NOT NULL,created_at INTEGER NOT NULL
) STRICT;
CREATE INDEX memory_note_target ON memory_notes(target,kind);
CREATE TABLE memory_denials(
 target TEXT PRIMARY KEY,claim TEXT,families TEXT NOT NULL
) STRICT;
CREATE TABLE memory_progress(
 source TEXT NOT NULL, phase TEXT NOT NULL, cursor INTEGER, total INTEGER,
 settled INTEGER NOT NULL DEFAULT 0, reason TEXT, needs_user_action INTEGER NOT NULL DEFAULT 0,
 progressed_at INTEGER, PRIMARY KEY(source,phase)
) STRICT;
CREATE TABLE memory_processed(
 source TEXT NOT NULL, phase TEXT NOT NULL, input TEXT NOT NULL,
 PRIMARY KEY(source,phase,input),
 FOREIGN KEY(source,phase) REFERENCES memory_progress(source,phase) ON DELETE CASCADE
) STRICT;
CREATE TABLE memory_export_epoch(epoch INTEGER NOT NULL) STRICT;
INSERT INTO memory_export_epoch VALUES(0);

CREATE TRIGGER memory_event_deleted AFTER DELETE ON events
WHEN EXISTS(SELECT 1 FROM memory_inputs WHERE event_id=old.event_id)
  OR EXISTS(SELECT 1 FROM memory_run_inputs WHERE event_id=old.event_id)
BEGIN
 DELETE FROM memory_notes WHERE kind IN ('correction','denial') AND target IN
 (SELECT m.id FROM memory_inputs m WHERE m.event_id=old.event_id);
 UPDATE memory_revisions SET unavailable=1,body=NULL,file_hash=NULL
 WHERE (kind,id,revision) IN (SELECT kind,id,revision FROM memory_inputs WHERE event_id=old.event_id);
 UPDATE memory_runs SET state='cancelled',staged='[]' WHERE state='running'
 AND run_id IN (SELECT run_id FROM memory_run_inputs WHERE event_id=old.event_id);
 UPDATE memory_export_epoch SET epoch=epoch+1;
END;
CREATE TRIGGER memory_block_invalidated AFTER UPDATE OF invalidated ON block_revisions
WHEN new.invalidated=1 AND old.invalidated=0
 AND EXISTS(SELECT 1 FROM memory_blocks WHERE block_id=new.block_id AND block_rev=new.rev)
BEGIN
 UPDATE memory_revisions SET unavailable=1,body=NULL,file_hash=NULL
 WHERE (kind,id,revision) IN (SELECT kind,id,revision FROM memory_blocks
   WHERE block_id=new.block_id AND block_rev=new.rev);
 UPDATE memory_export_epoch SET epoch=epoch+1;
END;
CREATE TRIGGER memory_source_policy AFTER UPDATE OF status,policy_json ON sources
WHEN (new.status='revoked' AND old.status<>'revoked') OR new.policy_json<>old.policy_json
BEGIN
 DELETE FROM memory_notes WHERE kind IN ('correction','denial') AND target IN
 (SELECT m.id FROM memory_inputs m JOIN events e USING(event_id) WHERE e.source_id=new.source_id);
 UPDATE memory_revisions SET unavailable=1,body=NULL,file_hash=NULL
 WHERE (kind,id,revision) IN (SELECT m.kind,m.id,m.revision FROM memory_inputs m JOIN events e USING(event_id)
   WHERE e.source_id=new.source_id);
 UPDATE memory_runs SET state='cancelled',staged='[]' WHERE state='running'
 AND run_id IN (SELECT r.run_id FROM memory_run_inputs r JOIN events e USING(event_id)
   WHERE e.source_id=new.source_id);
 UPDATE memory_export_epoch SET epoch=epoch+1;
END;
"#)
}
