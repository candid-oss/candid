# I3 新界面接入

**目标**：让用户在今天看到当前的事、承诺和日程，在回看核对原始依据，在关于我改写认识和收紧读者范围，或从悬浮球回答一个当前场景的问题。

**范围**：Mac 界面、本地通道客户端和隔离验收。Rust 投影与授权由 I1、I2、I4 提供。对照[界面设计](surfaces-design.md#layout)、[接口约定](respec-seams.md#read)和[实现分工](design-review.md#implementation)。

**完成后**：把已接通的行为并入[界面规范](../specs/design-system.md#design-logic)，把运行方式并入 [Mac README](../../apps/macos/README.md)，并删除本页。

## 实现选择

- 今天和关于我按现有设计使用连续阅读面。出处随用户展开现读，避免默认拉取正文。日期按本地日历日；一眼区取核心顺序的前 3 条，历史日不展示实时项。
- 读取中、成功空白、失败各自呈现。配置模型和是否开始记录独立于回填状态。写入得到响应后才重新读取，并用新结果更新界面。失败时先重读，保留仍可见条目的草稿。
- 「和我协作」的副本装到用户选的目录，文件名是 `Candid-Collaboration.md`。用版本和正文摘要识别本 App 管理的副本，供用户对照更新或移到废纸篓。同名的外部文件和用户手改的副本保留。安装过的副本不会随读者范围自动更新。
- 请求与可见字段按[通用响应](respec-seams.md#wire)解码。合成数据验证界面状态和写入交互；投影上线后再用共享样例逐项校验实际请求和响应。

## 接缝问题

| 依赖 | 接入动作 |
|---|---|
| E3、E4 合入主分支 | 安装今天、回看、关于我和悬浮球的新内容，接真实设置、引导、原始时间线和 QA 命令。 |
| E6 合入主分支 | 沿用迁移后的对话界面，把选定日期或此刻交给既有对话入口，验证跳过模型也能回看。 |
| I4 接入 I1、I2 真实投影 | 对照共享样例接入精确认识依据的现读、权限撤销、字符及录音区间、冷启动、用户操作和协作说明。选择题已按问题 ID、整数版本和选项 ID 编码，等真实投影验证失效版本的拒绝路径。 |

## 隔离预览

从仓库根目录运行。使用合成响应，生成今天和关于我六种状态、悬浮球和依据面板的独立视图快照。目录使用临时路径。

```sh
qa_dir="$(mktemp -d)"
CANDID_CONTEXT_QA_DIR="$qa_dir" CANDID_LANG=zh apps/macos/script/test.sh --filter ContextViewSnapshots
```

英文截图增加 `CANDID_LANG=en` 和 `CANDID_LOCALIZATION_TABLE="$PWD/apps/macos/Resources/Localizable.en.json"`。深色增加 `CANDID_CONTEXT_QA_DARK=1`。
