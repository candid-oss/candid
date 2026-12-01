# 记忆发布与恢复

**中文** · [English](memory-publication.en.md)

**状态**：部分实现。Rust 存储原语和冷启动阶段规则有独立合成测试。

本文规定记忆版本文件如何随 SQLite 提交发布、怎样按清单恢复和取备份，以及冷启动近期窗口的计算。记忆对象、运行权限和产品入口见[接缝约定](../plans/respec-seams.md#objects)。

<a id="overview"></a>

## 1. 概览

一次发布取得资料库 `memory/` 的共享文件锁，再开始 SQLite 写事务。调用方在事务内读取既有完成回执、复验本批条件并更新清单、派生数据、水位和回执。文件先完整写入再提交 SQLite。正式读取和备份以提交的清单为准。

<a id="files"></a>

## 2. 版本文件与恢复

- 版本文件存放于 `memory/versions/<SHA-256>.md`。按内容哈希命名使重试可以复用已准备好的文件。文件经同目录暂存、刷盘后以原子链接放入版本目录并刷盘目录，读取复验内容哈希。
- 快照读取者在取得 SQLite 快照前持有共享文件锁，完成清单文件读取或复制后释放。普通发布可与备份并行。恢复使用同一目录上的独占文件锁，在取得锁后才读取实时清单，防止把尚在发布或复制的文件当成孤儿。
- 恢复先校验清单列出的当前文件和保留的历史文件，再重建 `memory/entries/<id>.md` 和 `memory/changes/<id>.md` 的当前投影，清理失去引用的版本及中断留下的暂存文件。清单引用的文件缺失或校验失败时，恢复返回错误。
- 当前路径是可重建的投影。发布前中断时按旧清单恢复，SQLite 提交后中断时按新清单恢复。锁按打开文件描述符的寿命释放，进程退出后可以继续恢复。

<a id="coldstart"></a>

## 3. 冷启动阶段

近期窗口按用户时区取包含今天在内的 14 个日历日，返回含起点、不含终点的 UTC 毫秒区间。可恢复的等待计入该轮仍在处理。近期结算且有据时，进入较早回填前可显示「初步」。近期已结算而无有据结果时，按剩余任务进入回填或完成。

<a id="code"></a>

## 4. 实现位置

| 内容 | 代码 | 测试 |
|---|---|---|
| 提交事务、版本文件、清单与恢复 | [记忆发布](../../core/crates/candid-store/src/memory_publication/mod.rs) | [SQLite 与文件合成测试](../../core/crates/candid-store/tests/memory_publication.rs) |
| 冷启动近期窗口和阶段 | [冷启动](../../core/crates/candid-store/src/memory_coldstart.rs) | 同文件内的夏令时及阶段测试 |

<a id="open"></a>

## 5. 未实现与待定

| 项 | 状态 | 说明 |
|---|---|---|
| 生产记忆表、读取和写入、冷启动水位、正式备份与恢复 | 未实现 | 现有验证使用独立 SQLite 合成夹具。持久化接入须纳入 I1a 的出处及现有作业、删除与授权入口，并核验旧库迁移、撤销、正式备份的导出授权及标准日。 [待办](../roadmap.md#memory-publication) |

<a id="sources"></a>

## 6. 来源

- [ADR-025](../decisions/025-memory-publication.md)
- [接缝约定](../plans/respec-seams.md#agent-runs)
- [交叉核对](../plans/design-review.md#implementation)
