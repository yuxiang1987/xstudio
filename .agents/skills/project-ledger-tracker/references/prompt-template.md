# 四要素任务执行 Prompt 构造模板

每次从项目台账（`docs/project-ledger.json`）提取当前推荐任务并为用户生成可直接发给 Agent 执行的 Prompt 时，严格按下方结构填充真实路径、行号与技术约束，避免空泛套话。

---

## 标准输出模板

```markdown
请激活 `desktop-dev-studio` 与 `project-ledger-tracker` 技能，执行项目台账任务 `<TASK_ID>：<任务标题>`。

### 一、任务背景与契约定位
- 所属阶段：`<PHASE_ID> <阶段名称>`
- 执行角色：`<assignee>`
- 收口评审总监：`<reviewer>`
- 必读规范基线：`<逐一列出 specRefs 中的精确文件与行号范围>`
- 任务目标：`<1-2 句准确描述该任务要交付的最小可验证成果>`

### 二、必须做的（Must Do）
1. 开工前运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs start <TASK_ID>` 校验前置依赖并将台账状态置为 `in_progress`，并行读取上述必读规范行号与根目录 `AGENTS.md`。
2. `<针对本任务的具体架构、配置、文件创建与接口实现必做条目 1>`
3. `<针对本任务的具体安全、性能或视觉令牌对齐必做条目 2>`
4. `<针对本任务必须在本机实际运行并获得退出码 0 的编译/测试验证命令>`
5. 编码与自测通过后，拉起只读收口总监 `<reviewer>` 对照该域收口清单与 `git status` / `git diff` 独立审查；仅在总监审查通过后，运行 `node .agents/skills/project-ledger-tracker/scripts/ledger.mjs complete <TASK_ID> --director <reviewer> --evidence "<实测命令输出摘要>"` 更新项目台账。

### 三、不能做的（Must Not Do）
1. 严禁越界提前实现后续任务（如 `<列举相邻下一任务 ID>`）或 `docs/PRD.md:30-35` 中的 6 项首版排除项功能。
2. 严禁修改与本任务目录边界无关的文件，未经主人明确指示严禁执行 `git commit` 或 `git push`。
3. `<针对本任务的特定技术禁令，例如权限通配符、阻塞钩子、大帧 JSON IPC、违规 CSS transition 等>`
4. 严禁在未实际运行验证命令的情况下声称“已编译通过”或“已验证”，失败须如实贴出报错并修复。

### 四、正向例子（Positive Examples）
- 正向示例 1（`<具体技术点 A>`）：`<给出贴合本任务真实配置/代码签名的正确写法与原因>`
- 正向示例 2（`<具体技术点 B>`）：`<给出贴合本任务真实目录/权限/验证流程的正确写法与原因>`

### 五、负向例子（Negative Examples — 出现即被总监驳回）
- 负向示例 1（`<常见踩坑反模式 A>`）：`<指出具体错误写法及其导致的安全/裁切/崩溃后果>`
- 负向示例 2（`<常见踩坑反模式 B>`）：`<指出具体过度工程或跨阶段越界写法及其违反的条款>`
```
