# 记忆规则的接口交接

**状态**：进行中。v17 核心读写已接 I1a，I2 与 I4 可接入。

**目标**：I2 和 I4 使用同一份记忆规则和对象字段，持久化接入后沿用同一批校验。
**完成后**：生产行为并入[记忆规格](../specs/memory-publication.md#rules)。

<a id="interfaces"></a>

## 核心接口

| 使用方 | 输入与输出 |
|---|---|
| I1a → I1b | `BlockReading<EvidenceRef>` 接收 `day_blocks` 转换公开格式之前的核心单行，保留块 ID、版本、区间、主线、步骤、产出、旁支和待续。I1a 的 `context_block_event_ids` 用于授权复验和整块底层依赖。构造候选需另外从可信块成员取得准确引用及目标证据，不能依赖列表中截断的顶层 `refs`。 |
| I2 → I1b | 运行参数使用 `FrozenRun`、`LiveAttempt`；七种记忆工具写入解码为 `MemoryProposal<EvidenceRef>`。核心适配提供 `BatchAuthority`。调用 `start_memory_run` 固定本批范围，`memory_run_blocks`、`memory_run_references` 与 `memory_thread_candidates` 读输入，`stage_memory` 和 `memory_staged` 写读本批暂存，`finish_memory_run` 一次发布，`cancel_memory_run` 清理迟到尝试。水位通过 `MemoryBatchProgress` 核算，`memory_waiting` 登记可恢复等待。实际模型目的地和用量由运行时验收。 |
| I1b → I4 | 用 `memory_list`、`memory_read`、`memory_changes` 和 `memory_coldstart` 取已经过滤的结果。I4 路由把已鉴权的 `ContextAudience` 转为 `Audience`，保留现有请求字段、分页和授权绑定。返回正文和计数前调用 `visible`，将本次调用的来源、场景和客户端许可交给底层查询处理。 |
| I4 → I1b | 用户入口验证请求后调用 `memory_note`、`memory_correct`、`memory_deny`、`memory_audience` 或 `undo_memory_change`，由核心使用当前调用身份写入。 `MemoryProposal` 只解码记忆运行的操作。 |

<a id="choices"></a>

## 实现取舍

- 规则以确切任务键和可核对的动作作连接。读块主线的文字仅用于展示和候选材料。这样即使不同资料标题相似，依据也不会混到同一件事。语义不明时保留待判断状态。
- 纯规则对引用使用带类型参数的形状。接 I1a 时直接用原有 `EvidenceRef`，在核心解析版本、片段、证据家族和全部底层依赖，避免引入第二种引用序列化格式。
- I4 的读者档与记忆档序相同，可重用同一个枚举；身份校验、场景裁剪和结果大小仍由原有查询层负责。I2 的暂存观察也必须按确切版本和选择器解析，引用字符串或工具返回字段不构成授权。
- 记忆批次的权威校验包括用户受保护对象、语义否认、事实和框架上限。结构规则直接拒绝过期尝试、改过的版本、悬空链接、循环及越范围引用。发布后接收权威读集和真正的变更清单，排序、解释与呈现由消费方负责。

<a id="remaining"></a>

## 生产接入依赖

- 调用方接入已有作业队列与功耗闸门、实际模型用量和运行取消。I2 负责运行时，I4 负责路由、授权与审计。
- v17 写入来自可信未截断的块成员与整块底层出处。来源失效在同一个 SQLite 事务撤下影响的版本并取消在途运行。部分撤销按整个对象修订判断，用户后来的纠正优先。

<a id="standard-day"></a>

## 标准日副本验收

- 2026-11-23 的冻结副本升级到 v17 后，六项旧成绩单对照一致。读取到 81 个跨来源块，其中 29 个包含多个来源，与 I1a 的块数一致。
- 抽取三个获准块，用确定性规则各发布一条有出处的观察，三次均能从同一块修订读回并重放完成回执。新增模型调用为 0。
