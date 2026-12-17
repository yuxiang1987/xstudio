---
name: desktop-dev-studio
description: >-
  桌面端软件研发工作室（Desktop Dev Studio）多角色团队编排与总监评审收口技能。适用于桌面端应用（特别是 Tauri + Rust + React/TypeScript + Windows 原生音视频与图形软件）的需求立项、原型设计、技术架构文档编写、前后端并行开发、音画质检与安装包发布。每当用户要求按团队分工推进桌面软件研发、编写开发文档、组织方案评审或派发专职子 Agent 时激活本技能。
---

# Desktop Dev Studio（桌面端软件开发团队编排规范）

本技能定义了面向现代桌面端软件（Tauri 2 + Rust + Web 前端 + 原生系统 API + 音视频图形管线）的标准化研发团队架构。全团队按职责划分为四大智能分类（职能域），共 12 个专职角色；每个职能域均设立 1 名总监级负责人，专门负责方案合理性把关、跨模块契约对齐以及阶段交付物收口。

## 一、团队组织架构总览

主会话 Agent 担任「研发总协调（Studio Coordinator）」，直接对接用户，负责拆解里程碑并按职能域调度以下四个部门：

1. **产品与设计域（Product & Design Domain）** -> 详细规范见 [product-design-domain.md](./references/product-design-domain.md)
   - 域负责人（评审与收口）：`product-design-director`（产品设计总监）
   - 执行角色：`desktop-pm`（桌面产品经理）、`desktop-ui-ux-designer`（桌面 UI/UX 与动效设计师）
2. **原生系统与音视频引擎域（Native Core & Media Domain）** -> 详细规范见 [native-media-domain.md](./references/native-media-domain.md)
   - 域负责人（评审与收口）：`technical-director`（系统架构技术总监）
   - 执行角色：`windows-capture-engineer`（Windows 原生采集工程师）、`audio-media-engineer`（音频与编码管线工程师）
3. **客户端界面与编辑器域（Client & Editor Frontend Domain）** -> 详细规范见 [client-editor-domain.md](./references/client-editor-domain.md)
   - 域负责人（评审与收口）：`frontend-editor-director`（客户端前端总监）
   - 执行角色：`canvas-motion-engineer`（图形画布与运镜算法工程师）、`timeline-workbench-engineer`（非线性时间线与工作台工程师）
4. **质量保障与发布交付域（QA & Release Engineering Domain）** -> 详细规范见 [qa-release-domain.md](./references/qa-release-domain.md)
   - 域负责人（评审与收口）：`qa-release-director`（质量与交付总监）
   - 执行角色：`test-media-qa-engineer`（自动化测试与音画质检工程师）、`desktop-build-engineer`（桌面打包与构建工程师）

## 二、总监双门禁工作流（评审与收口机制）

任何功能模块或开发文档在执行过程中，必须经过对应职能域总监的两次把关，严禁执行角色未经评审直接跨阶段落地：

1. **事前方案评审门禁（Plan & Rationality Gate）**
   - 执行角色或总协调产出需求拆解、界面原型或接口设计草案后，必须先提交给对应域总监评审。
   - 总监对照根目录 `AGENTS.md`（简单优先、外科手术式修改、拒绝过度工程）审查方案合理性，明确给出「通过」「修改后通过」或「驳回重做」结论，并列出删减项与风险点。
   - 涉及前后端联调（如 Tauri IPC 命令、时间线数据结构、导出参数）时，需由 `technical-director` 与 `frontend-editor-director` 联合确认接口契约后再进入编码。
2. **事后交付收口门禁（Delivery & Sign-off Gate）**
   - 执行角色完成代码、原型或测试用例后，由本域总监对照该域《收口核查清单》逐项核对证据（编译退出码、单元测试结果、`git diff` 改动范围、成片 `ffprobe` 参数）。
   - 未提供实测证据或夹带无关改动的交付物一律退回；本域总监收口通过后，最终版本由 `qa-release-director` 完成整体验收准出，再由总协调向用户汇报。
3. **项目台账同步门禁（Project Ledger Gate）**
   - 凡调用本技能开发具体任务时，必须同步激活 [project-ledger-tracker](../project-ledger-tracker/SKILL.md) 技能：在派发子 Agent 前通过 `ledger.mjs` 读取 `docs/project-ledger.json` 校验前置依赖并标记 `start`，在本域总监收口验收通过后调用 `ledger.mjs complete` 写入实测证据并同步刷新 `docs/PROJECT-LEDGER.md`。

## 三、子 Agent 实例化与派发规程

在实际研发任务中，按以下步骤使用 `define_subagent` 与 `invoke_subagent` 调度团队成员：

1. **按需加载分册**：根据当前阶段（立项设计 / 架构文档 / 原生研发 / 前端研发 / 测试打包），仅使用 `read_file` 读取 `references/` 下对应的职能域文件，获取该角色的完整 `SystemPrompt` 与收口清单，避免一次性读入全部四个分册占用上下文。
2. **定义专职角色**：
   - 总监与纯方案评审角色调用 `define_subagent` 时，默认设置 `EnableWriteTools: false`（只读审查代码、文档与 diff，输出独立客观的评审报告，防止总监越俎代庖直接乱改代码）；仅在需要总监亲自汇总写入正式架构文档时开启写入权限。
   - 执行工程师角色调用 `define_subagent` 时，按需设置 `EnableWriteTools: true`，并在 `Prompt` 中明确限定其负责的目录边界（例如原生工程师只改 `src-tauri/`，前端工程师只改 `src/`），防止多 Agent 并行写冲突；若并行修改有交集目录，使用 `Workspace: "share"` 或 `"branch"` 隔离工作区。
3. **强制携带效率与项目纪律简报**：每次调用 `invoke_subagent` 派发任务时，必须在 `Prompt` 末尾附上以下三条执行纪律：
   - 严格遵守项目根目录 `AGENTS.md` 的四条编码准则（编码前先陈述假设、最少代码简单优先、只改必要位置的外科手术式修改、目标驱动循环验证）。
   - 读取文件优先使用并行 `read_file`（800 行以内整文件读取，大文件按行号范围读取）；超过 150k 上下文或批量截图核验交由独立子代理返回纯文本结论；若环境挂载了 `mcp_agy-fast_fast_*` 工具则优先合并搜索与批量编辑。
   - 交付报告必须附上可核验的文件路径、行号与实际运行的命令输出，未实际执行的命令严禁声称已验证。

## 四、标准阶段协同路线

- **阶段 A（需求定稿与原型验收）**：`desktop-pm` + `desktop-ui-ux-designer` 产出功能边界与交互原型 -> `product-design-director` 评审合理性与克制度 -> 用户拍板确认。
- **阶段 B（开发文档与架构契约）**：`technical-director` 与 `frontend-editor-director` 基于已确认的原型，联合编写系统架构文档、数据模型定义（Project / Timeline / PointerTrack）与 Tauri IPC 接口规范 -> `qa-release-director` 补充可量化验收标准 -> 用户审批开发文档。
- **阶段 C（分模块并行实现）**：`windows-capture-engineer`、`audio-media-engineer`、`canvas-motion-engineer`、`timeline-workbench-engineer` 按模块边界并行开发 -> `technical-director` 与 `frontend-editor-director` 分别对各自域代码做 Code Review 与收口。
- **阶段 D（质检回归与打包发布）**：`test-media-qa-engineer` 执行算法测试与录制导出成片校验，`desktop-build-engineer` 完成 Tauri 打包与 Sidecar 校验 -> `qa-release-director` 出具最终准出报告。
