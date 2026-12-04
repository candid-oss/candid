# 旧导出包草案 / Earlier portable package draft

**状态**：已归档。以下是被取代的导出映射。第一版范围见[产品意图](../product.md#principles)。

**导出映射**（未实现）：计划把库内容导出为可迁移包（范围 `agent_text`、`evidence_selected`、`full_owned`），包不需要本服务和任何模型即可阅读；导入先暂存再校验，按 `(source_id, source_key)` 与 `(artifact_id, revision)` 幂等写入，冲突进入冲突区，不覆盖已有数据。

| 本库内容 | 可迁移包中的形式 |
|---|---|
| `events` 和 `event_text` | 每条事件一个 `core.observation` 系列 artifact（`desktop.*`、`calendar.*` 等类型），正文按段落顺序还原，附 selector |
| `blobs` | `blobs/<sha256>`，manifest 中列出 hash 和大小 |
| `threads` | 独立 artifact，事件通过引用指向它 |
| `episodes`、`memories`、`corrections` | 对应层的 artifact，保留 revision 和来源 |
| `sources`、`clients`、`ai_*` 配置 | 写入 manifest 的配置部分，**不含**任何密钥和令牌 |
| `ai_calls`、`access_log` | 仅 `full_owned` 范围导出，JSONL 格式 |

**Export mapping** (not implemented): the plan is to export the library content as a portable package (scopes `agent_text`, `evidence_selected`, `full_owned`). The package can be read without this service and without any model. Import stages first and then validates, writes idempotently by `(source_id, source_key)` and `(artifact_id, revision)`, and puts conflicts in the conflict area without overwriting existing data.

| Content in this library | Form in the portable package |
|---|---|
| `events` and `event_text` | One `core.observation` family artifact per event (types such as `desktop.*`, `calendar.*`), with the body text restored in chunk order and a selector attached |
| `blobs` | `blobs/<sha256>`, with the hash and size listed in the manifest |
| `threads` | Separate artifacts; events point to them by reference |
| `episodes`, `memories`, `corrections` | Artifacts of the matching layer, keeping revision and source |
| `sources`, `clients`, `ai_*` config | Written to the config part of the manifest, with **no** keys or tokens |
| `ai_calls`, `access_log` | Exported only for the `full_owned` scope, in JSONL format |
