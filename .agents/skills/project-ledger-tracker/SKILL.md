---
name: project-ledger-tracker
description: >-
  XStudio 项目研发台账追踪、每日简报生成与标准化任务执行 Prompt 构造技能。每当调用 desktop-dev-studio 技能进行任务开发与总监验收、查询项目进度、询问“每日简报”、获取下一推荐开发任务或生成四要素（必须做的/不能做的/正向例子/负向例子）任务执行 Prompt 时，必须激活本技能读写项目台账。
---

# Project Ledger Tracker（项目台账追踪与每日简报规范）

本技能负责统一维护 XStudio 的全周期研发进度，并与 [desktop-dev-studio](../desktop-dev-studio/SKILL.md) 形成「开发前读取校验依赖 -> 执行与总监验收 -> 验收通过后回写证据更新台账」的严格闭环。

## 一、台账文件与可执行脚本

1. **唯一事实来源（SSOT）**：`docs/project-ledger.json`（存储 `P0` 至 `P7` 共 8 个阶段与 30 个原子任务的状态、前置依赖 DAG、执行角色、收口总监、规范索引与实测验收证据）。
2. **人类可读台账看板**：`docs/PROJECT-LEDGER.md`（由脚本根据 JSON 自动同步渲染，禁止跳过 JSON 单独手改 Markdown 表格）。
3. **内置台账脚本**：[ledger.mjs](./scripts/ledger.mjs)，通过 `run_command` 使用 `node`（或 `bun`）执行：
   - 查看简报摘要与下一任务：`node .agents/skills/project-ledger-tracker/scripts/ledger.mjs brief`（支持 `--json`）
   - 仅同步重新渲染 Markdown 看板：`node .agents/skills/project-ledger-tracker/scripts/ledger.mjs sync`
   - 启动任务（自动拦截未完成前置依赖的任务）：`node .agents/skills/project-ledger-tracker/scripts/ledger.mjs start <TASK_ID>`
   - 总监验收通过后回写证据并推进阶段：`node .agents/skills/project-ledger-tracker/scripts/ledger.mjs complete <TASK_ID> --director <DIRECTOR_ROLE> --evidence "<实测命令与核验结果摘要>"`
   - 阶段准出签字：`node .agents/skills/project-ledger-tracker/scripts/ledger.mjs accept-phase <PHASE_ID> --director <DIRECTOR_ROLE> --note "<阶段准出结论>"`

## 二、与 `desktop-dev-studio` 的强制闭环规程

每次调用 `desktop-dev-studio` 开发任何具体任务时，总协调 Agent 必须严格按以下三步操作台账：

1. **派发前读取与锁定（Pre-Flight Read）**
   - 运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs brief` 读取当前进度与目标任务。
   - 核实该任务的 `dependsOn` 前置依赖均已处于 `verified` 状态，阅读 `specRefs` 指向的 `docs/PRD.md`、`docs/TDD.md` 与 `docs/UI-DESIGN-SPEC.md` 精确行号内容。
   - 运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs start <TASK_ID>` 将任务置为 `in_progress`，再派发给对应的 `assignee` 专职子 Agent。
2. **总监独立收口（Director Gate）**
   - `assignee` 子 Agent 完成后，必须由台账中指定的 `reviewer` 职能域总监子 Agent 对照收口清单与真实命令输出（如 `cargo check`、`cargo test`、`bun test`、`tsc --noEmit`、`ffprobe`、`git diff`）执行只读验收。
   - 若总监判定未通过或缺少实测命令输出，严禁调用 `complete` 更新台账，任务继续保持 `in_progress` 直至修复复审通过。
3. **验收后回写更新（Post-Verification Writeback）**
   - 仅当 `reviewer` 总监明确给出验收通过结论且具备真实命令输出后，运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs complete <TASK_ID> --director <DIRECTOR_ROLE> --evidence "<关键实测证据>"`。
   - 脚本会自动原子更新 `docs/project-ledger.json`、重算阶段指针并同步刷新 `docs/PROJECT-LEDGER.md`。

## 三、“每日简报”响应标准

当用户发送“每日简报”（或询问今日简报、当前研发进度）时，先运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs brief --json` 获取最新精确数据，禁止估算数字，并固定包含以下三项输出：

1. **当前任务完成进度**：用一句话清晰汇报总体完成率、已验收任务数 / 总任务数及进行中任务数，并展示进度条（在支持 Orca 内嵌可视化的会话中同步渲染图形化进度条）。
2. **接下来最适合做的一个任务**：依据脚本基于前置依赖解锁状态、阶段先后与关键路径权重选出的唯一推荐任务（`recommended.task`），说明任务编号、标题、推荐理由、归属执行角色、收口总监及任务简述。
3. **可视化的项目结构状态**：清晰呈现 `P0` 至 `P7` 八个阶段中哪些阶段已验收（`accepted`）、当前所处阶段与具体任务位置、哪些阶段待启动（在 Orca 会话中优先结合 `orca-chat-visuals` 在 `$env:ORCA_CHAT_SCRATCH_DIR` 生成内嵌 HTML 阶段状态地图展示）。

## 四、标准化四要素任务执行 Prompt 生成规范

当用户要求提取某一任务并生成可直接发给 Agent 工作的执行 Prompt 时，先读取该任务在 `docs/project-ledger.json` 中的 `specRefs` 原文条款，再严格按照 [prompt-template.md](./references/prompt-template.md) 构造可直接复制发送的完整执行 Prompt，缺一不可地包含以下四个核心约束板块：

1. **必须做的（Must Do）**：明确交付文件路径、必读规范行号、核心实现要求、必须实测通过的验证命令以及通过总监验收后回写台账的命令。
2. **不能做的（Must Not Do）**：明确目录越界禁令、架构红线（如禁止跨 JSON IPC 传视频帧、禁止越期引入下一任务或 Non-Goal 功能、未经指令禁止 `git commit`）与代码纪律红线。
3. **正向例子（Positive Examples）**：结合该任务的具体代码、配置或命令场景，给出 2 至 3 条符合架构规范与 `AGENTS.md` 简单优先准则的正确做法示范。
4. **负向例子（Negative Examples）**：结合该任务最容易踩坑的反模式，给出 2 至 3 条一旦出现即会被收口总监直接驳回的错误做法警示。
