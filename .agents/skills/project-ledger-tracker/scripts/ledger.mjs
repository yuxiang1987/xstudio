#!/usr/bin/env node
/**
 * XStudio 项目台账管理与每日简报工具 (Zero-dependency ESM script for Node / Bun)
 *
 * Commands:
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs sync
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs brief [--json]
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs next [--json]
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs start <TASK_ID>
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs complete <TASK_ID> --director <ROLE> --evidence "<TEXT>"
 *   node .agents/skills/project-ledger-tracker/scripts/ledger.mjs accept-phase <PHASE_ID> --director <ROLE> --note "<TEXT>"
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, "../../../../");
const LEDGER_JSON_PATH = path.join(REPO_ROOT, "docs", "project-ledger.json");
const LEDGER_MD_PATH = path.join(REPO_ROOT, "docs", "PROJECT-LEDGER.md");

function nowIsoLocal() {
  const d = new Date();
  const off = -d.getTimezoneOffset();
  const sign = off >= 0 ? "+" : "-";
  const pad = (n) => String(Math.floor(Math.abs(n))).padStart(2, "0");
  return (
    `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}` +
    `T${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}` +
    `${sign}${pad(off / 60)}:${pad(off % 60)}`
  );
}

function loadLedger() {
  const raw = fs.readFileSync(LEDGER_JSON_PATH, "utf8");
  return JSON.parse(raw);
}

function saveLedger(ledger) {
  ledger.updatedAt = nowIsoLocal();
  const tmpPath = `${LEDGER_JSON_PATH}.tmp`;
  fs.writeFileSync(tmpPath, JSON.stringify(ledger, null, 2) + "\n", "utf8");
  fs.renameSync(tmpPath, LEDGER_JSON_PATH);
  fs.writeFileSync(LEDGER_MD_PATH, renderMarkdown(ledger), "utf8");
}

function makeProgressBar(done, total, width = 20) {
  const ratio = total > 0 ? done / total : 0;
  const filled = Math.round(ratio * width);
  return `[${"█".repeat(filled)}${"░".repeat(width - filled)}]`;
}

function computeRecommendedTask(ledger) {
  const taskMap = new Map(ledger.tasks.map((t) => [t.id, t]));
  const inProg = ledger.tasks.find((t) => t.status === "in_progress");
  if (inProg) {
    return { reason: "当前正在进行中的任务（优先推进闭环）", task: inProg };
  }

  const ready = ledger.tasks.filter((t) => {
    if (t.status !== "pending") return false;
    return (t.dependsOn || []).every((depId) => {
      const dep = taskMap.get(depId);
      return dep && dep.status === "verified";
    });
  });

  if (ready.length === 0) return null;

  const phaseOrder = new Map(ledger.phases.map((p, idx) => [p.id, idx]));
  ready.sort((a, b) => {
    const pa = phaseOrder.get(a.phaseId) ?? 99;
    const pb = phaseOrder.get(b.phaseId) ?? 99;
    if (pa !== pb) return pa - pb;
    if (Boolean(a.criticalPath) !== Boolean(b.criticalPath)) {
      return a.criticalPath ? -1 : 1;
    }
    return a.id.localeCompare(b.id, undefined, { numeric: true });
  });

  return {
    reason: ready[0].criticalPath
      ? "前置依赖已全部解锁，且位于最早阶段的主关键路径上"
      : "前置依赖已全部解锁的最早待办任务",
    task: ready[0],
  };
}

function computeStats(ledger) {
  const totalTasks = ledger.tasks.length;
  const verifiedTasks = ledger.tasks.filter((t) => t.status === "verified").length;
  const inProgressTasks = ledger.tasks.filter((t) => t.status === "in_progress").length;
  const percent = totalTasks > 0 ? Number(((verifiedTasks / totalTasks) * 100).toFixed(1)) : 0;

  const phaseSummaries = ledger.phases.map((p) => {
    const pTasks = ledger.tasks.filter((t) => t.phaseId === p.id);
    const pDone = pTasks.filter((t) => t.status === "verified").length;
    const pRun = pTasks.filter((t) => t.status === "in_progress").length;
    return {
      ...p,
      doneCount: pDone,
      inProgressCount: pRun,
      totalCount: pTasks.length,
      isCurrent: p.id === ledger.currentPhaseId,
    };
  });

  const rec = computeRecommendedTask(ledger);
  return {
    totalTasks,
    verifiedTasks,
    inProgressTasks,
    percent,
    progressBar: makeProgressBar(verifiedTasks, totalTasks, 20),
    currentPhaseId: ledger.currentPhaseId,
    phaseSummaries,
    recommended: rec,
  };
}

function statusLabel(st) {
  if (st === "verified" || st === "accepted") return "已验收";
  if (st === "in_progress") return "进行中";
  if (st === "blocked") return "受阻";
  return "待启动";
}

function renderMarkdown(ledger) {
  const stats = computeStats(ledger);
  const curPhase = stats.phaseSummaries.find((p) => p.id === ledger.currentPhaseId) || stats.phaseSummaries[0];
  const lines = [];
  lines.push("# XStudio 项目研发台账（Project Ledger）");
  lines.push("");
  lines.push(`最后更新时间 ${ledger.updatedAt}`);
  lines.push(`唯一数据源 \`docs/project-ledger.json\`（请通过 \`.agents/skills/project-ledger-tracker/scripts/ledger.mjs\` 更新，勿手工改表导致不同步）`);
  lines.push("");
  lines.push("## 1. 总体进度与当前位置");
  lines.push("");
  lines.push(`- 总体任务进度 \`${stats.progressBar}\` ${stats.percent}%（已验收 ${stats.verifiedTasks} / 共 ${stats.totalTasks} 项，进行中 ${stats.inProgressTasks} 项）`);
  lines.push(`- 当前所处阶段 \`${curPhase.id} ${curPhase.name}\`（已完成 ${curPhase.doneCount} / ${curPhase.totalCount} 项，状态为${statusLabel(curPhase.status)}）`);
  if (stats.recommended) {
    lines.push(`- 下一推荐任务 \`${stats.recommended.task.id}\` ${stats.recommended.task.title}（执行角色 \`${stats.recommended.task.assignee}\`，收口总监 \`${stats.recommended.task.reviewer}\`）`);
  }
  lines.push("");
  lines.push("## 2. 八大阶段验收状态总览");
  lines.push("");
  lines.push("| 阶段编号 | 阶段名称 | 阶段类型 | 计划周期 | 任务完成数 | 阶段状态 | 收口负责人 | 验收时间 |");
  lines.push("| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |");
  for (const p of stats.phaseSummaries) {
    const marker = p.isCurrent ? " (当前阶段)" : "";
    const cat = p.category === "added" ? "PM 护航阶段" : "指定核心阶段";
    lines.push(
      `| \`${p.id}\` | ${p.name}${marker} | ${cat} | ${p.schedule} | ${p.doneCount} / ${p.totalCount} | ${statusLabel(p.status)} | \`${p.signOffDirectors.join("`, `")}\` | ${p.acceptedAt || "待验收"} |`
    );
  }
  lines.push("");
  lines.push("## 3. 全量任务追踪明细表");
  lines.push("");
  lines.push("| 任务 ID | 所属阶段 | 任务名称 | 前置依赖 | 关键路径 | 执行角色 | 收口总监 | 状态 | 验收证据摘要 |");
  lines.push("| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |");
  for (const t of ledger.tasks) {
    const deps = t.dependsOn && t.dependsOn.length ? t.dependsOn.map((d) => `\`${d}\``).join(", ") : "无";
    const cp = t.criticalPath ? "是" : "否";
    const ev = t.evidence ? t.evidence.replace(/\|/g, "/").replace(/\r?\n/g, " ") : "待提交";
    lines.push(
      `| \`${t.id}\` | \`${t.phaseId}\` | ${t.title} | ${deps} | ${cp} | \`${t.assignee}\` | \`${t.reviewer}\` | ${statusLabel(t.status)} | ${ev} |`
    );
  }
  lines.push("");
  return lines.join("\n");
}

function parseFlag(args, flagName) {
  const idx = args.indexOf(flagName);
  if (idx === -1 || idx + 1 >= args.length) return null;
  return args[idx + 1];
}

function recomputePhasePointer(ledger) {
  for (const p of ledger.phases) {
    const pTasks = ledger.tasks.filter((t) => t.phaseId === p.id);
    const allVerified = pTasks.length > 0 && pTasks.every((t) => t.status === "verified");
    const anyStarted = pTasks.some((t) => t.status === "in_progress" || t.status === "verified");
    if (allVerified && p.status !== "accepted") {
      p.status = "accepted";
      p.acceptedAt = nowIsoLocal();
    } else if (!allVerified && anyStarted && p.status === "pending") {
      p.status = "in_progress";
    }
  }
  const firstUnaccepted = ledger.phases.find((p) => p.status !== "accepted");
  if (firstUnaccepted) {
    ledger.currentPhaseId = firstUnaccepted.id;
    if (firstUnaccepted.status === "pending") {
      firstUnaccepted.status = "in_progress";
    }
  }
}

const [, , cmd, ...rest] = process.argv;

if (!cmd || cmd === "help" || cmd === "--help") {
  console.log("Usage: node ledger.mjs <sync|brief|next|start|complete|accept-phase> [options]");
  process.exit(0);
}

const ledger = loadLedger();

if (cmd === "sync") {
  fs.writeFileSync(LEDGER_MD_PATH, renderMarkdown(ledger), "utf8");
  console.log(`Synced ${LEDGER_MD_PATH}`);
} else if (cmd === "brief") {
  const stats = computeStats(ledger);
  if (rest.includes("--json")) {
    console.log(JSON.stringify(stats, null, 2));
  } else {
    const cur = stats.phaseSummaries.find((p) => p.id === stats.currentPhaseId);
    console.log(`进度: ${stats.progressBar} ${stats.percent}% (${stats.verifiedTasks}/${stats.totalTasks} 已验收, ${stats.inProgressTasks} 进行中)`);
    console.log(`当前位置: ${cur.id} ${cur.name} (${cur.doneCount}/${cur.totalCount})`);
    console.log("阶段状态:");
    for (const p of stats.phaseSummaries) {
      const pointer = p.isCurrent ? " <-- 当前所处位置" : "";
      console.log(`  [${statusLabel(p.status)}] ${p.id} ${p.name} (${p.doneCount}/${p.totalCount})${pointer}`);
    }
    if (stats.recommended) {
      const t = stats.recommended.task;
      console.log(`下一推荐任务: ${t.id} - ${t.title}`);
      console.log(`推荐依据: ${stats.recommended.reason}`);
      console.log(`任务简述: ${t.summary}`);
      console.log(`负责角色: ${t.assignee} | 收口总监: ${t.reviewer}`);
      console.log(`规范参考: ${(t.specRefs || []).join(", ")}`);
    } else {
      console.log("全部任务均已验收完成或存在受阻项。");
    }
  }
} else if (cmd === "next") {
  const rec = computeRecommendedTask(ledger);
  console.log(JSON.stringify(rec, null, 2));
} else if (cmd === "start") {
  const taskId = rest[0];
  const task = ledger.tasks.find((t) => t.id === taskId);
  if (!task) {
    console.error(`Error: Task ${taskId} not found.`);
    process.exit(1);
  }
  const taskMap = new Map(ledger.tasks.map((t) => [t.id, t]));
  const unmet = (task.dependsOn || []).filter((d) => taskMap.get(d)?.status !== "verified");
  if (unmet.length > 0) {
    console.error(`Error: Cannot start ${taskId}. Unverified dependencies: ${unmet.join(", ")}`);
    process.exit(2);
  }
  task.status = "in_progress";
  recomputePhasePointer(ledger);
  saveLedger(ledger);
  console.log(`Started task ${task.id}: ${task.title}`);
} else if (cmd === "complete") {
  const taskId = rest[0];
  const director = parseFlag(rest, "--director");
  const evidence = parseFlag(rest, "--evidence");
  if (!taskId || !director || !evidence) {
    console.error('Usage: node ledger.mjs complete <TASK_ID> --director <ROLE> --evidence "<VERIFIED_OUTPUT>"');
    process.exit(1);
  }
  const task = ledger.tasks.find((t) => t.id === taskId);
  if (!task) {
    console.error(`Error: Task ${taskId} not found.`);
    process.exit(1);
  }
  task.status = "verified";
  task.completedAt = nowIsoLocal();
  task.evidence = `[${director} 验收通过 @ ${task.completedAt}] ${evidence}`;
  recomputePhasePointer(ledger);
  saveLedger(ledger);
  console.log(`Verified task ${task.id} by ${director}. Current phase is now ${ledger.currentPhaseId}.`);
} else if (cmd === "accept-phase") {
  const phaseId = rest[0];
  const director = parseFlag(rest, "--director") || "director";
  const note = parseFlag(rest, "--note") || "";
  const phase = ledger.phases.find((p) => p.id === phaseId);
  if (!phase) {
    console.error(`Error: Phase ${phaseId} not found.`);
    process.exit(1);
  }
  const pTasks = ledger.tasks.filter((t) => t.phaseId === phaseId);
  const unverified = pTasks.filter((t) => t.status !== "verified").map((t) => t.id);
  if (unverified.length > 0) {
    console.error(`Error: Cannot accept phase ${phaseId}. Unverified tasks: ${unverified.join(", ")}`);
    process.exit(2);
  }
  phase.status = "accepted";
  phase.acceptedAt = `${nowIsoLocal()} (${director}${note ? ": " + note : ""})`;
  recomputePhasePointer(ledger);
  saveLedger(ledger);
  console.log(`Accepted phase ${phaseId}.`);
} else {
  console.error(`Unknown command: ${cmd}`);
  process.exit(1);
}
