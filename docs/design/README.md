# 设计稿与样张

**状态**：已生效（2026-12-03 起）。

本目录收「怎么想的、长什么样」：主人审过的设计稿，以及浏览器里直接打开看的界面样张。

- **设计稿**写一块功能为什么这样设计、完整方案和取舍。它不是现状：现行行为以[规格](../specs/README.md)为准，两者冲突时以规格为准，并在设计稿状态行写明。
- **样张**是本地 HTML，在浏览器里打开即可看，一页里常并排放几个方向供主人选。选定哪一版记在[决定流水](../decisions/log.md)，选定后按它实现，代码注释引用样张的路径。
- 被新设计取代的设计稿移到[过程记录](../records/README.md)。

<a id="designs"></a>

## 设计稿

| 文件 | 内容 | 状态 |
|---|---|---|
| [memory.md](memory.md) | 记忆：跨来源记录怎样变成有出处、会更新、可纠正的认识；数据、处理节奏、验证 | 已定稿，部分实现 |
| [today.md](today.md) | Mac 首页：活动分段、日程、待办和过去的提问 | 竖向 B 已选，待实现 |
| [surfaces.md](surfaces.md) | 界面：今天、回看、关于我、悬浮球各给谁看什么，布局与交互 | 已定稿，部分实现 |
| [ai-tasks.md](ai-tasks.md) | AI 任务：AI 在 Candid 里承担哪些任务、怎么运行、交付什么 | 已定稿，部分实现 |
| [seams.md](seams.md) | 接缝约定：记忆、界面、AI 任务之间交接的对象、读写接口、读者范围、名字对照 | 已定稿，已实施 |
| [timeline.md](timeline.md) | 今天页横向时间线：布局原则、每一块放什么、尺寸与字数 | 已定稿，已实现 |

<a id="mockups"></a>

## 界面样张

在 `mockups/` 里，用浏览器打开 HTML 文件即可。`surfaces-base.css`、`surfaces-base.js` 是几张样张共用的样式和脚本。

| 样张 | 画的是什么 | 主人的选择 |
|---|---|---|
| [today-home.html](mockups/today-home.html) | 今天首页的三个方向 | 选 B「叙事」竖向首页（决定流水 2026-12-02）；尚未按它实现，见[细节反馈 D6](../feedback.md#d6) |
| [timeline-home.html](mockups/timeline-home.html) | 横向多轨时间线 | 已实现为现在的今天页，尺寸见 [timeline.md](timeline.md) |
| [floating-ball.html](mockups/floating-ball.html) | 悬浮球的几个方向 | 选 B，已实现 |
| [menu-bar.html](mockups/menu-bar.html) | 菜单栏面板的几个方向 | 选 A，已实现 |
| [library.html](mockups/library.html) | 资料页：录音与文件、录音详情 | 选 C，已实现 |

App 里的样式样张（设计系统的组件陈列）由代码生成，规则见[界面规范](../specs/design-system.md#checks)。
