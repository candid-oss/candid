# I2 读块、读取配方和记忆运行

**状态**。I1a 读块已接 v17 的生产批次，Mac App 经私有 Pi 暂存及原子发布。

## 已准备的素材

- [读块提示词](../../core/prompts/read-block.md)沿用 `summary`。模型只回块内短编号，I1a 能在核心把每条陈述映射回精确来源修订。模型未看到、看过但未引用的证据都计入 `uncited`。两类证据在合成夹具中各有一条，可分别核对输入覆盖和输出引用。
- [记忆整理技能](../../agents/memory/skills/memory-organize/SKILL.md)共用一份正文，首条实际执行者是 Pi。技能放在单独目录，因为当前 App 会列出普通技能目录中的正文，关闭事件钩子仍可手动运行。记忆技能在私有运行上下文授予本次范围后才交给执行者。
- [读取配方](../../core/workflows/read-recipes.json)列出当前任务先读的对象、允许关联的条目、匹配条件、详略和缺项处理。配方取读取上限，核心仍先校验任务、读者、有效范围及必要出处。`level` 是呈现详略，保持与认识深度独立。真正规则查询、对象匹配和授权沿当前核心实现接入。
- [运行设置](../../core/workflows/memory-runtime.json)固定第一轮合成检查的提示词、技能、记忆写入面和预算。暂存和完成分开。工具调用、模型调用、请求字节和输出量跨重试合计，输出用量未回报时保留已发放的上限，避免按零补发。每次尝试单独计墙钟，默认 120 秒。回执重报只返回原结果，来源授权变化后不返回含已撤权依据的回执。

## 接口核对与验收

- I1a 已采用同一读块提示词。日和周读取配方可直接按日期用 `day_blocks` 读取 `id`、`revision`、模型或规则草稿、`refs` 和 `ref_count`。顶层 `refs` 仅是列表投影；任何需冻结完整读集的记忆候选须按 `id` 和 `revision` 经 `context_block_event_ids` 复验。读取配方中的事、观察、候选与读者级认识还需要生产接口。 [I1a 交接](context-blocks-handoff.md#interfaces)
- I2 提供 [`MemoryBackend`](../../core/crates/candid-service/src/pi_memory.rs) 和 `MemoryGrant`。核心只发放一次票据，App 复用现有 `PiAgent`。I1b 草拟的 `FinishMemoryRun` 使用运行编号、整数尝试号和可空的文字变更说明，私有 Pi 工具采用同样的形状。暂存结构继续由 I1b 的类型校验。 [运行规格](../specs/memory-runtime.md)
- [独立模拟测试](../../core/crates/candid-service/tests/memory_runtime.rs)覆盖同一[合成批次](../../core/fixtures/memory-runtime/synthetic-batch.json)的发布、无变化、等待、撤权、完成重报、失败、限额与迟到用量。`PiAgentTests` 使用真实 App 启动器、私有套接字和回环模型覆盖当批权限、实际进程退出、取消、撤销来源、两类次数上限、用量缺失和没有完成回执的退出。合成后端的完成回执只用于运行验收。

```bash
cargo test --manifest-path core/Cargo.toml -p candid-service --test memory_runtime
apps/macos/script/test.sh --filter PiAgentTests
```

## 生产接线与验收边界

- 在现有作业队列按块修订领取，近期优先。自动领取沿用整理开关、质量报告、源授权和功耗；手动领取沿用「现在处理」。源或设置变了就重验，没有新后台轮询。结算、进度、撤销和完整引用沿 v17。 [I1b 交接](memory-rules-handoff.md#interfaces)
- 首批配方优先 A1–A4 和有限观察。只有独立的确切任务证据达到门槛时才为新事预留写入。旧事或旧认识照同一授权重验，将其全部来源作为模型目的地的依赖。事的多目标分合、旧观察替代以及其他条目在扩大配方范围时继续验收。
- App 交付用获准的真实对象。会前要点只使用带确切改期和取消信号的 EventKit 快照，并复验已入库修订。需跨日程应用关联的议题、约定、选择题和外部后台适配还待验证。 [运行与交付规格](../specs/memory-runtime.md)
- 合成 Pi 运行覆盖生产发布和无变化发布、终止、撤权、令牌、预算及用量。升级试验预置旧扩展和现有兼容依赖，通过 App 的正常选择逻辑启动。标准日只在临时副本离线重计，实质成绩项一致，新增模型调用为 0。
