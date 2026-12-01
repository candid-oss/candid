# 跨来源块与出处交接

**状态**：核心路径已接，等 I1b 接记忆发布和 I4 接查询入口。

<a id="interfaces"></a>

## 核心读接口

| 调用 | 用途 |
|---|---|
| `TimelineStore::day_blocks(&DayBlocksRequest, client_id)` | 按本地日期分页，返回 `blocks` 和 `next_cursor`。每次翻页重验当前授权。顶层 `refs` 最多给 64 条，`ref_count` 给去重总量；模型断言内的引用仍完整。I4 可直接绑定既定 `day_blocks(date)` 入口。 |
| `TimelineStore::context_block_event_ids(block_id, revision, client_id)` | 把某一块的具体修订解析为当时所需的全部底层事件 ID。I1b 在暂存与发布时传本次身份重验。缺失、失效或任何必要依据不可读时得到空值。可在已有事务内调用。 |
| `TimelineStore::refresh_context_blocks(utc_day_ms)` | 在核心单写者锁内，重切并提交一个 UTC 日的脏范围。用于后台及隔离副本实验。 |

块对外数据沿[接缝约定](respec-seams.md#objects)，附 `revision` 供 I1b 的发布读集固定。规则草稿有出处和来源，模型字段可为空。文字选择器以原修订为基准，录音临界区间使用相对原件的毫秒值。块和旧屏幕活动块有独立 ID，旧 `day` 仍返回原有时间窗和引用。生产查询注册留在 I4。

<a id="schema"></a>

## v16 持久化

- `blocks` 保存 `block_id`、当前区间、工作日、最后版本和当前修订指针；发布整个分区的修改与消费脏范围在同一事务内。
- `block_revisions` 以 `(block_id, rev)` 标识不可变可读修订。真实删除、撤权或证据修订会将对应旧内容移除并写入失效时间。旧 ID 的版本计数继续保留。
- `block_evidence` 以修订及证据顺序绑定底层事件，`ord=-1` 记录影响块边界的输入。按 `event_id` 可反查历史和当前版本，按 `object_kind,object_id` 捕捉整理后的消息和摘录修订。反查键可以用于清除下游派生内容，不能作为仍获授权的证明。
- `block_dirty` 合并按日的脏范围。切块器复用连续活动时段判断局部安全边界。UTC 工作日用于稳定回放，本地日期只决定读取窗口。
- `block_model_owners` 保存底层事件及其修订指纹，由创建模型记账记录的事务预留；同一个输入修订只属于一条重模型路径。它保留反查所需的标识和哈希。旧活动块具备完整兼容出处时可投影为新块的主线。若旧结果跨越新块边界且出处集合不完整，新块保留规则草稿，旧摘要照原入口读。

I1b 从 v16 升下一个版本，发布时把需要的块 ID 和版本固定进自己的出处与运行读集，并在提交前经核心重验所有底层事件。删除级联可顺 `block_evidence` 查受影响修订，再撤下自己的事、观察、认识与交付产物。块的公开写入、因果关系信号、新对象候选，以及 Candid App 内私有会话转成已授权时间线事件属于后续接线。 [整理层规格](../specs/curation.md#context-block-rules)
