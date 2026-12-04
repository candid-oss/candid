# 认识一个人：理论、产品与记忆系统参考

**状态**：已完成（2026-12-01）。文献与产品调研，没有在真实数据上做实验。

**问题**：Candid 要认识一个人，应该关注哪些方面、以什么为分析单位、数据能比本人多看见什么、怎样呈现才有助于反思？现有的 agent 记忆系统各自怎么组织记忆，哪些能借鉴？

**方法**：梳理人格心理学、个人信息学与人机交互里的反思研究；查看 Hermes Agent、OpenClaw、Orca 的公开文档；结合主人对 Today 的观察。没有在真实数据上验证。

本记录只收参考和判断，不放现行规则。被采用的部分在[认识框架](../understanding.md)里。

## 观察与数据

<a id="mcadams"></a>

### 一个人有哪些层面（人格心理学）

| 参考 | 是什么 | 对 Candid 的启发 |
|---|---|---|
| McAdams 人格三层次（McAdams & Pals, 2006） | 特质（稳定倾向）、具体适应（目标、价值、应对方式，随情境变化）、叙事身份（你怎么讲自己的故事） | 适合作骨架。特质最难看准、最易成标签；具体适应最适合用行为证据认识；叙事只能由用户写 |
| 五大人格（OCEAN） | 最主流的特质模型 | 可参考维度，不给用户打分 |
| Schwartz 基本价值理论（1992） | 十种普遍价值，彼此之间有张力 | 「关切」层的词汇，适合呈现取舍 |
| 自我决定理论（Deci & Ryan） | 幸福感来自自主、胜任、联结三种需要 | 「什么滋养你、什么消耗你」的结构 |

### 分析单位

| 参考 | 是什么 | 对 Candid 的启发 |
|---|---|---|
| 个人项目分析（Little, 1983） | 把人理解为一组正在推进的个人项目，按意义、可控、压力、进展、与他人的关系评估 | 与线索层几乎同构；给出描述「一件事对人意味着什么」的维度 |
| 当前关切（Klinger, 1975） | 未了结的目标会持续占用注意力 | 「反复回到却没说出口的事」可从回访痕迹检测 |
| 个人追求（Emmons, 1986） | 「我通常在努力……」 | 适合放进自述，再用证据对照 |
| 日重建法（Kahneman 等, 2004） | 把一天拆成片段，记做什么、和谁、感受 | 活动块是自动化的日重建，缺「和谁」「感受」 |
| 经验取样（Csikszentmihalyi） | 随机时刻记录状态，研究心流 | 「什么时候最投入」的方法论 |

<a id="soka"></a>

### 数据能比本人多看见什么

| 参考 | 是什么 | 对 Candid 的启发 |
|---|---|---|
| 自我与他人的知识不对称（Vazire, 2010） | 本人更了解内在状态（如焦虑）；旁观者更了解外显、带评价色彩的特质（如创造力） | 行为数据相当于全知的旁观者：外显模式以数据为准，内在状态以自述为准 |
| 乔哈里窗 | 公开、盲区、隐藏、未知四区 | 镜子的价值在盲区；隐藏区由用户决定是否交给 AI |
| 数字足迹预测人格（Kosinski 等, 2013；Youyou 等, 2015） | 仅凭点赞预测人格，准确度超过朋友 | 认识能力不是瓶颈，呈现方式和数据归属才是 |

### 怎样帮人反思

| 参考 | 是什么 | 对 Candid 的启发 |
|---|---|---|
| 超越全量记录（Sellen & Whittaker, 2010） | 批评生活日志只顾记录；提出五种用途：回忆、怀旧、检索、反思、记住意图 | Candid 现在主要做检索和记住意图，反思几乎空白 |
| 反思的层级（Fleck & Fitzpatrick, 2010） | 描述 → 描述性反思 → 对话式反思 → 转化性反思 → 批判性反思 | 镜子的渐进深度 |
| 个人信息学阶段模型（Li, Dey, Forlizzi, 2010） | 准备 → 采集 → 整合 → 反思 → 行动 | 多数量化自我产品停在整合 |
| Feltron 年度报告、Spotify Wrapped | 有叙事、有审美的个人数据回顾 | 同样的数据，讲法决定感受 |

### 产品与个人实践

| 参考 | 观察 |
|---|---|
| Stephen Wolfram《我人生的个人分析》（2012） | 几十年的邮件、按键、日程数据；同一个人跨十年的节律变化 |
| Exist.io | 跨来源相关性（「你在 X 的日子心情更好」）；是镜头的简化原型，也暴露只有相关、没有解释的局限 |
| Today | 主人观察：连上 Gmail 后不少用户感觉「一下子被看光」。认识能力没有问题，呈现的语气和内容有很强的导向性，决定了用户的主观感受 |
| ChatGPT 记忆 | 靠对话自述积累，没有证据链和结构 |

<a id="memory-systems"></a>

### Agent 记忆系统

| 系统 | 做法 | 可借鉴 | 不照搬 |
|---|---|---|---|
| Hermes Agent（Nous Research） | 两份有字数上限的 Markdown（关于世界的 MEMORY.md、关于用户的 USER.md），会话开始时整份放进系统提示；模型用工具增、改、删 | 小、有上限、可读、常驻 | 写入全凭模型一时判断，没有证据；记住的只是对话里说过的 |
| OpenClaw dreaming | 后台三段整理：light 去重暂存候选，REM 归纳主题，deep 按频率、相关、跨天出现打分后才写进长期记忆 | 候选与晋升分开，晋升有门槛 | 按固定时刻跑；主题归纳没有落到证据 |
| Orca（stablyai/orca，AI IDE） | 每个 bot 有 SOUL.md 和 MEMORY.md；有新对话的日子在凌晨 3 点后整理，改动可审阅、可撤销。等用户处理的事集中在「Needs you」一栏，被别人卡住的事标「Waiting」并写原因；一切按任务（worktree）组织 | 有新输入才整理；变更可撤销；等你与等别人分开；以「事」为单位 | 定时器触发；SOUL.md 式人格设定；替用户对外行动 |

**共同的局限**：三者记住的都是用户在对话里告诉 agent 的事，是证词。Candid 面对的是行为：来源多、未筛选、互相矛盾、大多没被说出口。它多出三个问题：来源偏差、矛盾的保留、随时间的变化。

## 结论

1. 认识框架用「基本盘 → 怎么运转 → 关切 → 变化与叙事，关系贯穿」作骨架，以 McAdams 三层次为主干，特质层默认不做。
2. 分析单位优先是「事」（个人项目、线索）和「人」。
3. 外显模式以数据为准，内在状态以自述为准（SOKA）。
4. 呈现按反思层级渐进：描述默认给，模式需打开，解读需邀请。
5. 记忆更新借鉴「候选与晋升分开」「有新输入才整理」「变更可审阅、可撤销」，触发改为事件加电源闸门，不用定时器；每条认识必须落到证据。

**被谁采用**：结论 1 至 4 写进[认识框架](../understanding.md)草稿，尚待主人确认；结论 5 列在[认识框架 v1 计划](../archive/understanding-v1-draft.md#candidates)的候选方案里。

## 来源

- McAdams, D. P., & Pals, J. L. (2006). A new Big Five. *American Psychologist*.
- Little, B. R. (1983). Personal projects: A rationale and method for investigation. *Environment and Behavior*.
- Klinger, E. (1975). Consequences of commitment to and disengagement from incentives. *Psychological Review*.
- Emmons, R. A. (1986). Personal strivings. *Journal of Personality and Social Psychology*.
- Kahneman, D., et al. (2004). A survey method for characterizing daily life experience: The day reconstruction method. *Science*.
- Vazire, S. (2010). Who knows what about a person? The self–other knowledge asymmetry (SOKA) model. *Journal of Personality and Social Psychology*.
- Kosinski, M., Stillwell, D., & Graepel, T. (2013). *PNAS*；Youyou, W., Kosinski, M., & Stillwell, D. (2015). *PNAS*.
- Sellen, A. J., & Whittaker, S. (2010). Beyond total capture. *Communications of the ACM*.
- Fleck, R., & Fitzpatrick, G. (2010). Reflecting on reflection. *NordiCHI*.
- Li, I., Dey, A., & Forlizzi, J. (2010). A stage-based model of personal informatics systems. *CHI*.
- Wolfram, S. (2012). The Personal Analytics of My Life.
- [Hermes Agent 文档](https://hermes-agent.nousresearch.com/docs)
- [OpenClaw dreaming 文档](https://docs.openclaw.ai/concepts/dreaming)
- [Orca](https://github.com/stablyai/orca)、[Orca bots 文档](https://orca.dev/docs/bots)
