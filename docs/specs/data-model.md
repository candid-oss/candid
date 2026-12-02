# 数据模型：分层、证据分级与存储预算

**中文** · [English](data-model.en.md)

**状态**：部分实现。分层、内容寻址去重、媒体压缩、截图预算、90 天截图与日志留存和旧草稿清理已实现。证据分级、精简记录、用量统计和策略表未实现。

本文规定数据的**骨架与策略**：分层、证据分级、保真度阶梯、去重、存储预算、省空间的存储方案、删除与压缩的连带关系、从 v8 起的升级路径。不规定具体表结构和字段，见 [存储规格](storage.md)；不规定整理层的流程，见 [整理层规格](curation.md)；不规定查询接口，见 [查询规格](query.md)。现状测量和验证结果见 [存储实测](../research/storage-measurements.md)。

去重阈值、自动整理规则和编码参数属于策略，可以随时调整；schema 只保证能表达它们。

<a id="overview"></a>

## 1. 概览

数据按五层存放，越往上越可以丢弃重算；空间主要花在截图和录音原件，所以治理的重点是原件的编码、去重和按级别降级，同时让每次精简都留痕、不破坏上层引用。

| 层 | 例子 | 治理方式 | 状态 |
|---|---|---|---|
| 原件 | 截图、录音、附件字节 | 内容哈希去重；WebP/AAC 编码；按预算降级 | 部分实现 |
| 记录 | 窗口切换、邮件、发给 AI 的话 | 采集时去重；日志按保留期清理 | 部分实现 |
| 派生 | OCR、转写、片段、抽取 | 可删除重算 | 已实现 |
| 记忆 | 人物、事实、承诺 | 有修订，链到证据 | 已实现 |
| 纠正 | 改名、合并、删除决定 | 独立保存，重算不覆盖 | 已实现 |

本节以下各节的状态见各节标注，汇总见[未实现与待定](#open)。

<a id="features"></a>

## 2. 初期功能与所需数据

第一版做扎实前五项，后两项只留位置：

| 功能 | 典型问题 | 需要的数据 |
|---|---|---|
| 回忆与检索 | 「上周和某某聊过预算吗」 | 记录、段落全文索引、人物 |
| 给 agent 的上下文 | 「我在做什么、最近关心什么」 | 片段摘要、当前状态、小而精的画像 |
| 承诺与待办 | 「我答应过谁什么」 | 从片段抽取的承诺，带出处和处理状态 |
| 日回顾 | 「今天干了什么」 | 片段、时间统计 |
| 人物和项目页 | 「和某某的所有往来」 | 实体、别名、提及 |
| 画像与偏好（留位置） | 「我喜欢怎样的回复」 | 长期记忆，证据门槛高 |
| 主动建议（留位置） | 「现在该提醒什么」 | 以上各层加注意力信号 |

这些功能需要的数据高度重合：带出处的记录、片段、实体、抽取结果。schema 围绕这几样东西设计，不为单个功能建表。

<a id="principles"></a>

## 3. 原则

1. **记录可以精简，但每次精简都留痕。** 原件和记录允许按规则降级或删除，前提是：写下精简了什么、按哪条规则、何时、省了多少；引用它的派生内容和记忆仍然成立，只是出处标明「原件已压缩为文字」或「原件已删除」。（留痕未实现：精简记录表不存在，见第 6 节）
2. **去重分三个时机**：采集时不写重复的（画面没变、文字没新内容）；入库时按内容寻址合并（同一份字节、同一段文字只存一次）；事后整理时合并近似的（相邻的近似截图、近似段落族）。（各时机的状态见第 7 节）
3. **规则是数据，不写进 schema。** schema 提供分级、保真度、精简记录和用量统计这些「挂钩」；具体策略（多久降级、阈值多少）存成可修改的策略行，由核心的整理任务执行。（未实现：当前阈值是代码常量）
4. **你的标记和纠正优先于任何自动规则。** 被你钉住的内容、你的纠正直接指向的证据，自动整理不会动。（未实现：没有钉住机制，截图预算只按年龄和是否已有文字排序）
5. **派生内容可以删掉重算，你的纠正不会被重算覆盖。**（已实现：`corrections` 独立成表，删除按墓碑流程清理派生内容）
6. **大段内容只存一份。** 正文进段落表，二进制进原件仓库；其他地方只存引用和区间，不存副本。（已实现，见第 7、9 节）

<a id="layers"></a>

## 4. 分层

| 层 | 内容 | 可变性 |
|---|---|---|
| **原件** | 截图、录音、附件的字节，按内容哈希存放 | 字节不改；可以被更省空间的表示替换（见第 6 节） |
| **记录** | 来源上报的事实：窗口切换、收到邮件、你发给 AI 的话 | 内容不改；时间范围只能延长（合并重复时）；可以按规则删除 |
| **派生** | OCR、转写、片段、抽取结果、实体候选、索引 | 可以整体删除后重算；必须写明生成者、模型、提示词版本、置信度 |
| **记忆** | 整合后的人物、事实、偏好、承诺 | 有修订记录；每条都链接到下层证据 |
| **纠正** | 你的改名、合并、标记、删除决定 | 独立保存，重算后仍然生效 |

OCR 和转写属于派生，不属于记录：它们由原件经模型生成，换了模型可以重算。截屏片段的输入目前仍放在 `store_meta` 的 `screen.input/…` 键里（已瘦身为引用，见第 12 节），尚未迁入派生层的表（未实现）。

<a id="tiers"></a>

## 5. 证据分级（未实现）

每条记录和每个原件都有一个**保留级别**，决定自动整理时的先后和底线。代码里没有 `events.tier`、`tier_by` 和 `blobs.tier`，也没有按级别执行的整理任务。

| 级别 | 含义 | 自动整理 |
|---|---|---|
| `pinned` 钉住 | 你手动标记的，或你的纠正直接指向的 | 不动 |
| `key` 关键 | 被片段或抽取结果当作主要证据 | 排在普通之后处理，底线由策略决定 |
| `normal` 普通 | 一般记录 | 按策略降级 |
| `ephemeral` 临时 | 没有新内容的重复帧、界面固定文字为主的截图、被合并掉的近似项 | 最先清理 |

- 级别由规则计算，你可以手动覆盖；手动覆盖记为纠正，规则重算不会改掉。
- 引用关系变化时级别随之上调；引用消失后可以回落。
- **记忆不要求对应到具体的文字或截图。** 一条关键事实往往是从许多片段、多次过程里归纳出来的，它的证据是片段和抽取结果这些派生内容，而不是某一张图。所以记忆不会把原件钉住，原件被压缩或删除也不影响记忆成立；证据链只需要能往下追到它实际依据的那一层。关键证据不设固定底线。
- 级别也作用于记录的原件：同一张截图被多条记录引用时，取最高的级别。

<a id="fidelity"></a>

## 6. 保真度阶梯与精简记录

原件按类型有一条保真度阶梯，自动整理只会沿阶梯往下走：

| 类型 | 阶梯（从高到低） | 状态 |
|---|---|---|
| 截图 | WebP 原件 → WebP 缩略图和已识别文字。存储预算不足时可提前转成仅文字。 | 已实现 |
| 录音 | 处理用的 WAV（处理完即删） → AAC（见第 9 节） → 只留转写 → 只留记录元数据 | WAV 到 AAC 已实现；只留转写、只留元数据未实现 |
| 附件、文档 | 原件 → 只留提取的文字 → 只留元数据 | 未实现 |
| 派生 JSON | 结构化入表后删除文件；必须保留的用压缩格式存放 | 压缩存放已实现；入表后删除文件未实现 |

每一次降级都写进 **精简记录**（`reductions`）：对象、原保真度、新保真度、规则编号、时间、前后字节数。精简不可撤销，所以执行前要能**预演**：会释放多少空间、影响哪些条目、哪些引用会变成「只剩文字」。

精简记录和预演都未实现（`reductions` 表不存在）。现有的「只留文字」降级由 `screenshot_budget.rs` 执行：删除截图的 `original` 原件，保留事件、OCR 文字、AX 证据和元数据；释放的字节数和张数累计在 `store_meta`（`screenshot_budget.freed_bytes`、`screenshot_budget.freed_screenshots`），并出现在应用统计里，不是逐条记录。

<a id="dedup"></a>

## 7. 去重

| 时机 | 做法 | schema 需要的支持 | 状态 |
|---|---|---|---|
| 采集时 | 画面和上一张相同（感知哈希距离在阈值内）就不存新图，改为延长上一条记录的时间范围并计数 | 记录有 `end_ms` 和 `repeat_count`，允许只延长不改内容 | 部分实现：App 的采样策略按内容签名跳过没变的读取（`DesktopContentSignature`），连续打字按规则合并并计 `payload.merge.samples`；截图感知哈希去重和 `repeat_count` 列未实现；`events.end_ms` 已有 |
| 入库时 | 同一份字节只存一次（内容哈希）；同一段文字只存一次（段落哈希） | `blobs` 以哈希为键；`text_chunks` 以规范化哈希唯一 | 已实现（`blobs.sha256` 主键、`text_chunks.chunk_hash` 唯一） |
| 入库时 | 近似段落归族（SimHash，规则见[整理层规格](curation.md)） | 段落族表 `chunk_families` | 部分实现：屏幕文字投影里用 SimHash 给行归族（`screen_cleanup.rs`），没有 `chunk_families` 表 |
| 事后整理 | 相邻的近似截图合并为一条，只保留代表帧；被合并的降为 `ephemeral` 后按策略清理 | 原件有感知哈希 `phash`；精简记录写明合并关系 | 未实现（`blobs` 没有 `phash`；`screen_excerpt.rs` 用缩略图差异决定哪些截图送去摘录，不合并也不删除存储） |

近似合并的底线：数字、否定、代码的变化算新内容，不能被合并掉（规则在[整理层规格](curation.md)）。

<a id="budget"></a>

## 8. 存储预算

- **你设上限**：总量上限，可再按类别细分（截图、录音、文字与数据库），完全由你决定，不预设固定值。界面根据实测的压缩效果给出参考：按你最近的采集量，某个上限大约能保留多少天的截图、多少小时的录音。（部分实现：只有截图一类。App 把目标字节数（约上限的 90%）经 `POST /local/desktop/free-space` 交给核心；分类上限和天数参考未验证）
- **用量统计**：按「类别 × 保留级别 × 日期」维护用量汇总表，界面和整理任务直接读，不用每次扫描全库。（未实现：`storage_usage` 不存在）
- **超出时**：整理任务按「级别从低到高、时间从旧到新、保真度从高到低」挑选降级对象，直到回到上限以下；钉住的不动。（部分实现：截图预算从最旧的开始，先降已有文字的截图，最近 7 天（常量 `SCREENSHOT_KEEP_RECENT_MS`）的不动；无级别、无钉住）
- **先预演，再执行**：自动整理第一次触发或单次影响较大时，先给你一份预演说明；你可以设成以后自动执行。（未实现）
- **策略存为数据**：保留天数、阈值、编码参数都是策略行，改策略不需要改 schema，也不需要迁移。（未实现：`retention_policies` 不存在，现为代码常量）

<a id="storage"></a>

## 9. 节省空间的存储方案

数值是在真实数据上实测后定的，原始数据见[存储实测](../research/storage-measurements.md)。

1. **截图存为 WebP（质量约 60）**（已实现）。12 张真实截图上，WebP 质量 60 平均约 122 KB，约为 JPEG 的三分之一，OCR 字符召回与 JPEG 质量 40、HEIC、AVIF 在同一波动范围内。选 WebP 的原因：编码快；Windows 和浏览器都能直接显示；HEIC 在 Windows 上要装扩展；AVIF 编码慢。
   - OCR 在压缩前对原始画面做；存下来的图主要给人看，以及以后需要时再识别。App 把原始像素交给 `candid encode-webp`，核心静态链接 libwebp 编码。
   - 副屏、非焦点窗口再降分辨率（未实现）。
2. **截图去重**：采集时的感知哈希去重，加上事后的相邻近似合并（未实现，见第 7 节）。
3. **截图保留 90 天**。桌面采集切到直写后，核心按截图时间将满 90 天的 WebP、JPEG 和 PNG 原件换成最长边 512 像素的 WebP 缩略图，保留已识别的文字和事件引用。回看可显示缩略图。若解码或写入失败，保留原件，24 小时后重试。空间不足时仍按[截图预算](#budget)提前处理。
4. **录音**：
   - Mac 录音边录边写成 AAC（分片 MP4，单声道；16 kHz 及以下 48 kbps，更高采样率最多 64 kbps），每秒定稿一个片段：意外退出最多丢最后一秒，下次启动时恢复。一个录音一个文件，只有超过一天才切开（`apps/macos/Sources/Candid/Recording/SegmentedRecordingWriter.swift`、`RecordingJournal.swift`）。
   - 旧的先写 WAV、处理完由核心换成 AAC 的路径只用于导入时带 `compact_to` 的旧分片：编码用系统 `afconvert`，在存储锁之外运行，换原件是一次原子替换。
   - 选 AAC（`.m4a`）：Mac 和 Windows 都有系统自带编码器；转写模型识别前重采样到 16 kHz 单声道，更高采样率用不上；48 kbps 约为 WAV 的十五分之一。不选 MP3（低码率最差）；Opus 更小但 Mac 上要带编码库。
   - **放行条件**：同一段录音压缩前后，转写结果基本一致，且声纹匹配分数下降不超过阈值。声纹识别本身信度偏低，要先把它的基线做可靠，这一条才有判别力。（未验证）
   - 旧的 WAV 分段由后台转换转成 AAC（已实现，见第 12 节）。
5. **数据库瘦身**：
   - `store_meta` 只放小配置；截屏片段的输入和修订进派生层的表，不再存两份。（部分实现：修订已删除、输入已瘦身为引用；输入仍在 `store_meta`，未迁入派生表。`settings` 表未建，`store_meta` 仍兼作配置）
   - 证据定位只存段落编号和字符区间，不存正文。（已实现：`screen-selector/2`）
   - 同步进度只存位置，不存内容。（部分实现：AI 会话条目已有 `agent_session_entries`、`agent_file_counts` 两张检查点表，旧的内联进度在新批次整批提交后转出（`core/crates/candid-store/src/agents/checkpoints.rs`）；路径和哈希只存一次未实现）
   - 派生 JSON 用压缩格式存放（已实现）：raw DEFLATE（RFC 1951），blob 的 mime 为 `application/json+deflate`，后缀 `.json.deflate`，`sha256` 是压缩后字节的哈希；新写入的即压缩，旧的由后台分批转换（`json_blobs.rs`、服务层 `json_compaction.rs`）。旧设计里写的「zstd」没有采用。派生 JSON 入表未实现。
6. **后台清理**。变更流、访问日志和模型调用记录保留 90 天。活动片段和汇总已被取代的草稿修订保留 30 天。录音及认识没有按年龄清理规则。后台作业 `store.retention` 由待清理记录的到期时间和相关库写入触发，按轻作业通过电源闸门，完成后记 CPU、墙钟时间和清理计数。暂停[自动整理](workflows.md#organization-setting)期间，清理仍按原来的电源规则执行。
7. **旧存储退役**：只保留一个数据根目录；旧桌面台账和旧媒体库在转换后删除，核心里对应的迁移和对账代码一并删除。（部分实现：台账已在作者本机移出资料库；`migration.rs`、`desktop.rs` 里的迁移与切换代码仍在，`durable.rs` 里的旧媒体表仍建）
8. **WAL 上限**：SQLite 的 `journal_size_limit` 设为 64 MB，打开库和关闭时截断 WAL（已实现，`store.rs`）。

<a id="tables"></a>

## 10. 表清单（骨架）

只列表和关键字段与状态；字段级清单以 `core/crates/candid-store/src/schema.rs` 为准，说明见[存储规格](storage.md)。当前 `SCHEMA_VERSION` 为 17。

| 组 | 表 | 设计要求 | 状态 |
|---|---|---|---|
| 来源与记录 | `sources`、`source_cursors`、`threads` | 来源与授权；同步位置只存位置并有大小上限；会议、对话、邮件串 | 已实现（游标大小上限未实现：代码里没有对游标长度设限） |
| | `events` | 新增 `end_ms` 可延长、`repeat_count`、`tier`、`tier_by` | 部分实现：有 `end_ms`；`repeat_count`、`tier`、`tier_by` 未实现 |
| 原件与文字 | `blobs` | 以 `sha256` 为键；新增 `fidelity`、`codec`、`phash`、`replaced_by`、`tier` | 部分实现：`sha256` 键、`mime_type`、`rel_path`；其余新增列未实现，编码靠 mime 与后缀区分 |
| | `event_blobs`、`text_chunks`、`event_text`、全文索引 | 引用当前表示；段落与引用；可重建的投影 | 已实现 |
| | `chunk_families` | 近似段落族 | 未实现 |
| 派生与记忆 | `episodes`、`entities`、`entity_aliases`、`entity_mentions`、`memories`、`corrections` | 修订模型；人物与项目；长期记忆 | 已实现 |
| | `extractions` | 承诺、请求、决定、问题、话题，带处理状态 | 未实现：整理层改以 `items` 系列表承载条目，见[人物与条目规格](people-items.md) |
| | `evidence` | 统一证据链接表，取代各自的证据表 | 未实现：仍是 `episode_evidence` 和 `memory_sources` |
| 存储治理 | `retention_policies`、`reductions`、`storage_usage` | 策略行、精简记录、用量汇总 | 未实现 |
| 运行、访问与审计 | `jobs`、`job_checkpoints`、`changes`、`tombstones`、`clients`、`access_log`、`proposals`、`ai_providers`、`ai_models`、`ai_roles`、`ai_calls` | 沿用；墓碑原因增加 `compacted`；访问日志加保留期 | 已实现；日志 90 天；`compacted` 原因未实现 |
| | `settings` | 小配置，取代 `store_meta` 的配置用途 | 未实现 |

**待删除**：`media_migrations` 等旧迁移用的表；`record_audit`、`record_revisions`、`record_selected`、`digests` 等未启用的表，等到真正需要时按本文骨架重新加。（未实现：这些表仍由 `schema.rs`、`durable.rs` 创建）

<a id="deletion"></a>

## 11. 删除与压缩的连带关系

1. 删除或压缩前先算出受影响的集合：由目标派生的内容、引用它的记忆和纠正、会失效的索引条目。预演和执行用同一套计算。（部分实现：删除流程会算受影响集合；预演入口未实现）
2. **删除**：写墓碑，立即对查询和 agent 隐藏；取消相关作业；删除派生内容和索引；清理无人引用的段落和原件（`delete.rs`）。（已实现）
3. **压缩**：不写墓碑，写精简记录；原件替换为低一级的表示；引用它的证据链接标为「已压缩」，引用仍然有效。（部分实现：原件替换已有，且截图预算的文件删除遵循第 2 点的顺序，先事务内删行、提交后删文件；精简记录和「已压缩」标记未实现）
4. 迟到的作业在提交前检查墓碑和精简记录，已删除或已压缩的内容不会被重新生成或还原。（部分实现：墓碑检查已有；精简记录检查随 `reductions` 一起未实现）

<a id="migration"></a>

## 12. 从 v8 升级

已公开发布的版本可能带着 v8 的库，所以沿用核心的事务升级链（v8 → v9 → …），每一步打开库时自动执行、失败回滚（`schema_upgrade.rs`，测试 `candid-store/tests/schema_upgrade.rs`）。当前版本为 14。

| 版本 | 内容 | 状态 |
|---|---|---|
| v9 | 删除只写不读的截屏片段修订；片段输入不再存原文，用时从段落表重建 | 已实现（测试 `v8_upgrade_stores_large_content_once`） |
| v10 | 片段输入和证据定位不再逐行重复事件 ID 和段落族哈希；证据定位改为 `screen-selector/2`，查询接口读取时还原成原来的格式 | 已实现（升级代码在同一条链上；没有 v10 专项测试） |
| 一次性转换 | 已有截图转 WebP、派生 JSON 压缩（raw DEFLATE）、旧 WAV 录音转 AAC、WAL 上限 | 已实现：后台分批、可续跑、幂等（`library_conversion.rs`、`json_blobs.rs`、`media_compaction.rs`）；测试覆盖截图转换（`tests/library_conversion.rs`）和 AAC（`tests/audio_compaction.rs`），派生 JSON 转换只有单元测试 |
| 旧桌面台账 | 逐字节核对无差异后移出资料库 | 已在作者本机执行；对应的迁移和对账代码仍待删除（未实现） |

升级里的实测空间变化见[存储实测](../research/storage-measurements.md)。尚未做的步骤：`screen.text` 记录里内嵌的证据改为引用（属于记录本身，要先确认不影响记录指纹）；AI 会话条目的路径和哈希只存一次；分级、保真度、精简记录、用量统计的表和整理任务。这些列在下面的待定表里。

<a id="schema-history"></a>

### 表结构沿革

版本沿革：v2 增加 `ai.prompt`、`ai.work` 与 `agent_event_revisions`；v3 持久队列与媒体表（`durable.rs`）；v4 邮件、浏览器历史来源种类、`quoted` 字段、`source_deleted` 墓碑原因、`browser.visit`；v5 派生层的 `digests`、`entities`、`entity_aliases`、`entity_mentions` 与 `jobs.feature`；v6 查询索引与 `background_revisions` 变更计数；v7 来源 `mac.system_audio`；v8 Agent 会话检查点两表与媒体投影变更计数；v9 删除只写不读的截屏片段修订、片段输入改存引用；v10 证据定位改为 `screen-selector/2`（读取时还原）；v11 整理层表（见[整理层](curation.md)）；v13 作业能耗账（`jobs.cpu_ms` 等四列）；v12 Agent 会话与条目表（见[整理层](curation.md)、[人物与条目](people-items.md)）。 v14 增加项目文件夹来源和文件变化事件。v15 增加 Candid AI 对话和已授权外部会话的保留摘要。 v16 增加跨来源块、修订、反向出处、待重切范围和重模型归属。v17 增加记忆修订、暂存、出处、冷启动水位和 Markdown 提交清单。

<a id="code"></a>

## 13. 实现位置

| 内容 | 代码 | 测试 |
|---|---|---|
| 表结构、升级链、WAL 上限 | `core/crates/candid-store/src/schema.rs`、`schema_upgrade.rs`、`store.rs` | `candid-store/tests/schema_upgrade.rs` |
| WebP 编码、截图缩略图 | `candid-store/src/webp.rs`、`candid-cli`（`encode-webp`）；App 侧 `apps/macos/Sources/DesktopPlatform/DesktopWebPEncoder.swift` | `webp.rs` 内单元测试、`candid-cli/tests/cli.rs` |
| 一次性转换（JPEG 到 WebP、WAV 到 AAC） | `candid-store/src/library_conversion.rs`、`candid-service/src/library_conversion.rs` | `candid-store/tests/library_conversion.rs` |
| 派生 JSON 压缩 | `candid-store/src/json_blobs.rs`、`candid-service/src/json_compaction.rs` | `json_blobs.rs` 内单元测试 |
| 录音压缩 | `candid-store/src/media_compaction.rs`、`candid-service/src/audio_compaction.rs` | `candid-service/tests/audio_compaction.rs` |
| 截图预算 | `candid-store/src/screenshot_budget.rs`；入口 `candid-service/src/local.rs` 的 `/local/desktop/free-space` | `candid-store/tests/screenshot_budget.rs` |
| 按年龄降级、旧草稿和日志清理 | `candid-store/src/retention.rs`、`candid-service/src/retention.rs` | `candid-service/tests/lifecycle.rs` |
| 屏幕文字近似归并 | `candid-store/src/screen_cleanup.rs` | `candid-store/tests/screen_pipeline.rs` |
| 删除顺序 | `candid-store/src/delete.rs` | `candid-store/tests/ingest.rs`、`curated.rs`、`items.rs`、`merge.rs` |
| 采集时内容签名 | `apps/macos/Sources/DesktopCore/DesktopSamplingPolicy.swift`（`DesktopContentSignature`） | 没有专项测试 |

<a id="open"></a>

## 14. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 证据分级（`tier`、`tier_by`、钉住） | 未实现 | 第 5 节 |
| 精简记录 `reductions` 与预演 | 未实现 | 第 6、11 节 |
| 用量汇总 `storage_usage`、分类上限与界面参考 | 未实现 | 第 8 节 |
| 策略行 `retention_policies` | 未实现 | 阈值现为代码常量 |
| 截图感知哈希（`phash`）、`repeat_count`、事后近似截图合并 | 未实现 | 第 7 节 |
| `chunk_families` 表 | 未实现 | 现有 SimHash 只在屏幕文字投影里用 |
| `evidence` 统一证据表、`extractions` 表、`settings` 表 | 未实现 | 第 10 节 |
| 墓碑原因 `compacted`，压缩后的「已压缩」引用标记 | 未实现 | 第 11 节 |
| 截屏片段输入迁入派生表 | 未实现 | 第 4、9 节 |
| `screen.text` 记录内嵌证据改为引用 | 未实现 | 要先确认不影响记录指纹 |
| AI 会话条目的路径和哈希只存一次 | 未实现 | 实测直接逐行转出会让表从 82 MB 涨到 221 MB，必须先去掉重复 |
| 旧迁移与对账代码、旧媒体表删除 | 未实现 | 第 9 节第 7 点 |
| 音频压缩放行条件（转写与声纹对比） | 未验证 | 声纹基线要先做可靠 |
| 副屏、非焦点窗口降分辨率 | 未实现 | |
| 采集时不存重复截图的实际效果 | 未验证 | 收益未计入已有的空间估算 |
| 派生 JSON 入表后删除文件 | 未实现 | |
| 验证方法：第 2 节每个功能挑两三个真实问题跑一遍；对比转换前后空间；去重与近似合并用评估集检查误合并 | 待做 | 评估集见[整理层规格](curation.md) |
| 派生流程在真实数据上的效果 | 未验证 | 整条链（摘录、活动块、人物、条目）在合成数据上由全流程测试 `lifecycle.rs` 跑通；真实数据上的效果看标准日成绩单 |

<a id="sources"></a>

## 15. 来源

- 旧文档 `docs/legacy/data-model-v1.md` 的第 2 至 12 节（第 1 节现状测量和第 13 节验证结果去了[存储实测](../research/storage-measurements.md)，第 13 节的待定项并入上表）。
- 第 13 节「已决定」的五条（存储上限由你设、记忆不钉住原件、录音存 AAC、截图存 WebP、按年龄降级默认开启）已写进本文第 5、8、9 节，日期记录见[决定流水](../decisions/log.md)。
- 本文取代旧[时间线库规格](../legacy/timeline-v1.md)的数据根目录布局、数据结构和现有数据迁移三部分中与存储治理重叠的内容；表结构细节在[存储规格](storage.md)。
