import type {
  EventBlock,
  ImageRef,
  SessionBlock,
  SessionMessage,
  ThinkingBlock,
  ToolCallBlock,
  ToolResultBlock,
  ToolStatus,
  ToolKind,
  TurnIndex,
} from "@/types";

// Shared by the reader and the non-streaming transcript fallback. Formatting,
// filtering, virtual rows and tool-specific styling stay with the reader.
/** OpenCode step-finish 的 tokens / 费用，并入该段最后一步（或最终回复）的元信息 */
export interface StepCost {
  tokens?: number;
  costUsd?: number;
  reason?: string;
}

interface StepBase {
  /** 稳定 key：展开状态、搜索命中、虚拟列表行 key 都用它 */
  id: string;
  cost?: StepCost;
}

export interface ToolStep extends StepBase {
  kind: "tool";
  /** 调用所在消息；孤儿结果为结果所在消息 */
  messageIndex: number;
  /** 缺省表示无配对的结果（Grok Build 之类），显示为通用「工具输出」 */
  call?: ToolCallBlock;
  result?: ToolResultBlock;
  resultMessageIndex?: number;
  /** 有结果取结果状态；无结果为 pending（旧 content 兜底出来的调用为 unknown） */
  status: ToolStatus;
}

export interface ThinkingStep extends StepBase {
  kind: "thinking";
  messageIndex: number;
  block: ThinkingBlock;
}

/** 过程中的助手说明（最终回复之前的 Text） */
export interface NoteStep extends StepBase {
  kind: "note";
  messageIndex: number;
  text: string;
}

/** 过程中的图片（Codex ImageView 等） */
export interface ImageStep extends StepBase {
  kind: "image";
  messageIndex: number;
  image: ImageRef;
}

/** 夹在执行过程中间的事件（子代理消息、Gemini info…） */
export interface EventStep extends StepBase {
  kind: "event";
  messageIndex: number;
  block: EventBlock;
  /** 同一条 system 消息里跟在事件后的正文（Codex agent_message） */
  body?: string;
}

/** 按风格配置合并的步骤：Codex Explored、Claude「Called X N times」 */
export interface MergedStep extends StepBase {
  kind: "merged";
  mergeKind: "explored" | "mcp";
  server?: string;
  children: ToolStep[];
  status: ToolStatus;
}

export type TimelineStep =
  | ToolStep
  | ThinkingStep
  | NoteStep
  | ImageStep
  | EventStep
  | MergedStep;

export interface TurnEvent {
  id: string;
  messageIndex: number;
  block: EventBlock;
  body?: string;
}

export interface TurnQuestion {
  messageIndex: number;
  text: string;
  images: ImageRef[];
  ts?: number;
}

export interface TurnFinal {
  messageIndex: number;
  text: string;
  images: ImageRef[];
  ts?: number;
  model?: string;
  cost?: StepCost;
}

/**
 * 章节：Claude Code desktop 里模型用 `mark_chapter` 打的导航点。
 * 不算执行步骤，单独成行，目录里也列出来。
 */
export interface TurnChapter {
  /** 稳定 key（行 key、目录 key） */
  id: string;
  messageIndex: number;
  title: string;
  summary?: string;
  /** 章节后面紧跟的顶层步骤（合并后）的 id；缺省表示排在本轮所有步骤之后 */
  beforeStepId?: string;
}

export interface SessionTurn {
  /** turnId（同一 turnId 再次出现时加 `#n` 后缀保证唯一） */
  key: string;
  /** 在 turns 数组里的下标 */
  index: number;
  firstMessageIndex: number;
  lastMessageIndex: number;
  question?: TurnQuestion;
  /** 提问之前的事件（模型切换、压缩、斜杠命令…） */
  leadingEvents: TurnEvent[];
  /** 执行过程（已按风格合并） */
  steps: TimelineStep[];
  /** 本轮里的章节标记（文档顺序） */
  chapters: TurnChapter[];
  final?: TurnFinal;
  /** 最终回复之后的事件（中断、Hook 错误、PR 链接…） */
  trailingEvents: TurnEvent[];
  /** 注入型消息的下标（默认隐藏，决策 D10） */
  injected: number[];
  /** 本轮所有 step-finish 的费用（含没有落到任何步骤上的段） */
  stepCosts: StepCost[];
  aborted: boolean;
  ts?: number;
  endTs?: number;
}

export interface StepGrouping {
  readonly readSearchRuns: boolean;
  readonly mcpSameServerRuns: boolean;
}

export const UNGROUPED_STEPS: StepGrouping = Object.freeze({
  readSearchRuns: false,
  mcpSameServerRuns: false,
});

export const LEGACY_CALL_PREFIX = "legacy:";

/** 章节标记的 MCP 工具名（完整名形如 `mcp__ccd_session__mark_chapter`），与后端 claude.rs 一致 */
export const MARK_CHAPTER_TOOL = "mark_chapter";

/**
 * 是不是章节标记调用。只认工具名、不认 server（桌面端内部名可能改）；
 * 后端拿不到章节标题时 title 会退回 `server.tool`，那种按普通 MCP 调用显示。
 */
export const isChapterCall = (block: ToolCallBlock): boolean => {
  if (block.kind !== "mcp" || !block.rawName.startsWith("mcp__")) return false;
  if (!block.rawName.endsWith(`__${MARK_CHAPTER_TOOL}`)) return false;
  const title = block.title.trim();
  return title.length > 0 && !title.endsWith(`.${MARK_CHAPTER_TOOL}`);
};

const LEGACY_TOOL_LINE = /^\[Tool(?::\s*([^\]]+))?\](?:\s+(.*))?$/;

const hasText = (block: SessionBlock) =>
  block.type === "text" && block.text.trim().length > 0;

/**
 * 消息的有效块：有 blocks 用 blocks；旧后端（blocks 缺失）按 content 兜底——
 * tool 角色整段当无配对输出，assistant 的 `[Tool: X] title` 行当调用。
 */
export const effectiveBlocks = (
  message: SessionMessage,
  messageIndex: number,
): SessionBlock[] => {
  if (message.blocks && message.blocks.length > 0) return message.blocks;
  const content = message.content ?? "";
  if (!content.trim()) return [];
  if (message.role === "tool") {
    return [
      {
        type: "tool_result",
        callId: "",
        status: "unknown",
        preview: content,
        totalLen: content.length,
        lineCount: content.split("\n").length,
        truncated: false,
      },
    ];
  }
  if (message.role !== "assistant") return [{ type: "text", text: content }];

  const blocks: SessionBlock[] = [];
  let pending: string[] = [];
  const flush = () => {
    const text = pending.join("\n").trim();
    if (text) blocks.push({ type: "text", text });
    pending = [];
  };
  content.split(/\r?\n/).forEach((line) => {
    const match = LEGACY_TOOL_LINE.exec(line.trim());
    if (!match) {
      pending.push(line);
      return;
    }
    flush();
    const rawName = match[1]?.trim() || "Tool";
    blocks.push({
      type: "tool_call",
      id: `${LEGACY_CALL_PREFIX}${messageIndex}:${blocks.length}`,
      rawName,
      kind: "other",
      title: match[2]?.trim() || rawName,
      inputPreview: "",
      inputTotalLen: 0,
    });
  });
  flush();
  return blocks;
};

/**
 * 消息的纯文本：有 blocks 时拼接 Text 块（后端不再下发 content 投影），
 * 旧后端没有 blocks 时用 content。带 full 的 Text 只含预览，全文按需取。
 */
export const messageText = (message: SessionMessage): string =>
  message.blocks && message.blocks.length > 0
    ? message.blocks
        .flatMap((block) => (block.type === "text" ? [block.text] : []))
        .join("\n\n")
    : (message.content ?? "");

/** 真人提问：非注入的 user 消息，含非空文本或图片 */
const isQuestionMessage = (message: SessionMessage, index: number) =>
  message.role === "user" &&
  !message.injected &&
  effectiveBlocks(message, index).some(
    (block) => hasText(block) || block.type === "image",
  );

/** 按 turnId 把连续消息分组；旧数据没有 turnId 时按提问递增 */
const groupMessages = (messages: SessionMessage[]) => {
  const groups: { key: string; start: number; end: number }[] = [];
  const seen = new Map<string, number>();
  let autoTurn = 0;
  let lastId: string | undefined;
  messages.forEach((message, index) => {
    let id = message.turnId;
    if (!id) {
      if (isQuestionMessage(message, index)) autoTurn += 1;
      id = `auto-${autoTurn}`;
    }
    const last = groups[groups.length - 1];
    if (last && lastId === id) {
      last.end = index;
      return;
    }
    lastId = id;
    const times = seen.get(id) ?? 0;
    seen.set(id, times + 1);
    groups.push({
      key: times === 0 ? id : `${id}#${times}`,
      start: index,
      end: index,
    });
  });
  return groups;
};

const joinTexts = (blocks: SessionBlock[]) =>
  blocks
    .filter(hasText)
    .map((block) => (block as { text: string }).text)
    .join("\n\n");

/**
 * 最终回复：turn 内最后一条含非空 Text 的 assistant 消息里、位于本轮最后一个 tool_call
 * 之后的 Text 块。最后一个 tool_call 在这些 Text 之后 → 本轮没有最终回复。
 * 返回 [消息下标, 起始块下标]。
 */
const locateFinal = (
  messages: SessionMessage[],
  blocksOf: (index: number) => SessionBlock[],
  start: number,
  end: number,
): [number, number] | undefined => {
  let lastCall: [number, number] = [-1, -1];
  for (let i = start; i <= end; i += 1) {
    if (messages[i].injected) continue;
    blocksOf(i).forEach((block, j) => {
      // 章节标记不是执行步骤：它跟在回复后面时，前面的文本仍是最终回复
      if (block.type === "tool_call" && !isChapterCall(block)) {
        lastCall = [i, j];
      }
    });
  }
  for (let i = end; i >= start; i -= 1) {
    const message = messages[i];
    if (message.role !== "assistant" || message.injected) continue;
    if (i < lastCall[0]) return undefined;
    const from = i === lastCall[0] ? lastCall[1] + 1 : 0;
    if (blocksOf(i).slice(from).some(hasText)) return [i, from];
  }
  return undefined;
};

const buildTurn = (
  messages: SessionMessage[],
  group: { key: string; start: number; end: number },
  turnIndex: number,
  grouping: StepGrouping,
): SessionTurn => {
  const { key, start, end } = group;
  const blockCache = new Map<number, SessionBlock[]>();
  const blocksOf = (index: number) => {
    let blocks = blockCache.get(index);
    if (!blocks) {
      blocks = effectiveBlocks(messages[index], index);
      blockCache.set(index, blocks);
    }
    return blocks;
  };

  let questionIndex = -1;
  for (let i = start; i <= end; i += 1) {
    if (isQuestionMessage(messages[i], i)) {
      questionIndex = i;
      break;
    }
  }
  const finalAt = locateFinal(messages, blocksOf, start, end);

  const turn: SessionTurn = {
    key,
    index: turnIndex,
    firstMessageIndex: start,
    lastMessageIndex: end,
    leadingEvents: [],
    steps: [],
    chapters: [],
    trailingEvents: [],
    injected: [],
    stepCosts: [],
    aborted: false,
  };

  const steps: TimelineStep[] = [];
  // 章节及其在原始步骤序列里的位置（合并步骤后再换算成 beforeStepId）
  const chapters: { chapter: TurnChapter; at: number }[] = [];
  const chapterCalls = new Set<string>();
  const callSteps = new Map<string, ToolStep>();
  // 本轮所有调用 id：Claude Code 偶尔先写结果、后写调用记录（异步子代理启动时），
  // 这种「早到」的结果先挂起，等调用出现再配上，而不是当成孤儿输出
  const laterCalls = new Set<string>();
  for (let i = start; i <= end; i += 1) {
    if (messages[i].injected) continue;
    blocksOf(i).forEach((block) => {
      if (block.type === "tool_call" && block.id) laterCalls.add(block.id);
    });
  }
  const earlyResults = new Map<
    string,
    { block: ToolResultBlock; messageIndex: number }
  >();
  let finalCost: StepCost | undefined;
  let segmentStart = 0;
  const finalImages: ImageRef[] = [];
  const finalTexts: SessionBlock[] = [];

  for (let i = start; i <= end; i += 1) {
    const message = messages[i];
    if (message.ts !== undefined) {
      turn.ts ??= message.ts;
      turn.endTs = message.ts;
    }
    if (message.injected) {
      turn.injected.push(i);
      continue;
    }
    let lastEventInMessage: EventStep | TurnEvent | undefined;
    blocksOf(i).forEach((block, j) => {
      const id = `${key}:${i}:${j}`;
      const inFinal =
        finalAt !== undefined && i === finalAt[0] && j >= finalAt[1];
      switch (block.type) {
        case "text": {
          if (inFinal) {
            finalTexts.push(block);
            return;
          }
          if (i === questionIndex || !block.text.trim()) return;
          // system 消息里跟在事件后的正文并入该事件
          if (message.role === "system" && lastEventInMessage) {
            lastEventInMessage.body = block.text;
            return;
          }
          steps.push({ kind: "note", id, messageIndex: i, text: block.text });
          return;
        }
        case "image": {
          if (i === questionIndex) return;
          if (inFinal) {
            finalImages.push(block.image);
            return;
          }
          steps.push({
            kind: "image",
            id,
            messageIndex: i,
            image: block.image,
          });
          return;
        }
        case "thinking": {
          if (!block.text && !block.summary && !block.redacted) return;
          steps.push({ kind: "thinking", id, messageIndex: i, block });
          return;
        }
        case "tool_call": {
          if (isChapterCall(block)) {
            if (block.id) chapterCalls.add(block.id);
            chapters.push({
              chapter: {
                id,
                messageIndex: i,
                title: block.title.trim(),
                summary: block.detail?.trim() || undefined,
              },
              at: steps.length,
            });
            return;
          }
          const step: ToolStep = {
            kind: "tool",
            id,
            messageIndex: i,
            call: block,
            status: block.id.startsWith(LEGACY_CALL_PREFIX)
              ? "unknown"
              : "pending",
          };
          if (block.id && !callSteps.has(block.id)) {
            callSteps.set(block.id, step);
            const early = earlyResults.get(block.id);
            if (early) {
              earlyResults.delete(block.id);
              step.result = early.block;
              step.resultMessageIndex = early.messageIndex;
              step.status = early.block.status;
            }
          }
          steps.push(step);
          return;
        }
        case "tool_result": {
          // 章节标记的返回值没有信息量，不显示
          if (block.callId && chapterCalls.has(block.callId)) return;
          const owner = block.callId ? callSteps.get(block.callId) : undefined;
          if (owner && !owner.result) {
            owner.result = block;
            owner.resultMessageIndex = i;
            owner.status = block.status;
            return;
          }
          if (
            !owner &&
            laterCalls.has(block.callId) &&
            !earlyResults.has(block.callId)
          ) {
            earlyResults.set(block.callId, { block, messageIndex: i });
            return;
          }
          steps.push({
            kind: "tool",
            id,
            messageIndex: i,
            result: block,
            resultMessageIndex: i,
            status: block.status,
          });
          return;
        }
        case "event": {
          if (block.kind === "aborted") turn.aborted = true;
          const beforeQuestion =
            questionIndex >= 0
              ? i <= questionIndex
              : !steps.some((step) => step.kind !== "event");
          if (beforeQuestion) {
            // 轮首事件（如 Codex 目标）同样收下后面的正文
            lastEventInMessage = { id, messageIndex: i, block };
            turn.leadingEvents.push(lastEventInMessage);
            return;
          }
          lastEventInMessage = { kind: "event", id, messageIndex: i, block };
          steps.push(lastEventInMessage);
          return;
        }
        case "step": {
          if (block.phase === "start") {
            segmentStart = steps.length;
            return;
          }
          const cost: StepCost = {
            tokens: block.tokens,
            costUsd: block.costUsd,
            reason: block.reason,
          };
          turn.stepCosts.push(cost);
          if (steps.length > segmentStart) {
            steps[steps.length - 1].cost = cost;
          } else {
            finalCost = cost;
          }
          segmentStart = steps.length;
          return;
        }
      }
    });
  }

  // 事件之后再没有别的步骤 → 不算过程中的事件，移到最终回复之后
  let lastWorkStep = -1;
  steps.forEach((step, index) => {
    if (step.kind !== "event") lastWorkStep = index;
  });
  const trailing = steps.splice(lastWorkStep + 1) as EventStep[];
  turn.trailingEvents = trailing.map(({ id, messageIndex, block, body }) => ({
    id,
    messageIndex,
    block,
    body,
  }));

  if (questionIndex >= 0) {
    const question = messages[questionIndex];
    const blocks = blocksOf(questionIndex);
    turn.question = {
      messageIndex: questionIndex,
      text: joinTexts(blocks),
      images: blocks.flatMap((block) =>
        block.type === "image" ? [block.image] : [],
      ),
      ts: question.ts,
    };
  }
  if (finalAt) {
    const message = messages[finalAt[0]];
    turn.final = {
      messageIndex: finalAt[0],
      text: joinTexts(finalTexts),
      images: finalImages,
      ts: message.ts,
      model: message.meta?.model,
      cost: finalCost,
    };
  }
  turn.steps = mergeSteps(steps, grouping);
  turn.chapters = chapters.map(({ chapter, at }) => {
    // 事件移到回复之后时 steps 会变短，at 越界即「排在所有步骤之后」
    const next = steps[at];
    const top =
      next &&
      turn.steps.find(
        (step) =>
          step === next ||
          (step.kind === "merged" && step.children.includes(next as ToolStep)),
      );
    return top ? { ...chapter, beforeStepId: top.id } : chapter;
  });
  return turn;
};

/**
 * SessionMessage[] → SessionTurn[]。
 * 分组按 turnId（后端：Codex 原生 turn_id，其余按真人提问递增 `t{n}`）；旧数据缺 turnId 时按提问自行递增。
 * 配对在 turn 内按 callId 做：无结果 → pending；无调用的结果 → 通用「工具输出」步骤。
 */
export const buildTurns = (
  messages: SessionMessage[],
  grouping: StepGrouping = UNGROUPED_STEPS,
): SessionTurn[] => {
  return groupMessages(messages).map((group, index) =>
    buildTurn(messages, group, index, grouping),
  );
};

// ─── TOC ──────────────────────────────────────────────────────────────────

const QUESTION_PREVIEW_CHARS = 80;

const previewText = (text: string) => {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > QUESTION_PREVIEW_CHARS
    ? `${flat.slice(0, QUESTION_PREVIEW_CHARS)}…`
    : flat;
};

/**
 * 前端自算的轮次索引（旧后端 / 一次性 get_session_messages 没有 Header 时用）。
 * 与后端一致：只收有真人提问或斜杠命令的轮，排除纯注入轮。
 */
export const buildTurnIndex = (turns: SessionTurn[]): TurnIndex[] =>
  turns.flatMap((turn) => {
    const slash = turn.leadingEvents.find(
      (event) => event.block.kind === "slash_command",
    );
    if (!turn.question && !slash) return [];
    const summary = summarizeTurn(turn);
    return [
      {
        turnId: turn.key,
        firstMessageIndex: turn.firstMessageIndex,
        lastMessageIndex: turn.lastMessageIndex,
        questionPreview: previewText(
          turn.question?.text || slash?.block.text || "",
        ),
        ts: turn.question?.ts ?? turn.ts,
        stepCount: summary.stepCount,
        errorCount: summary.errorCount,
        hasFinalReply: Boolean(turn.final),
        aborted: turn.aborted,
      },
    ];
  });

export const isFailureStatus = (status: ToolStatus) =>
  status === "error" || status === "interrupted";

export const isFailureStep = (step: TimelineStep) =>
  (step.kind === "tool" || step.kind === "merged") &&
  isFailureStatus(step.status);

// ─── 合并 ─────────────────────────────────────────────────────────────────

const mergeKeyOf = (step: TimelineStep, grouping: StepGrouping): string => {
  if (step.kind !== "tool" || step.status !== "success" || !step.call) {
    return "";
  }
  const { kind, server } = step.call;
  if (grouping.readSearchRuns && (kind === "read" || kind === "search")) {
    return "explored";
  }
  if (grouping.mcpSameServerRuns && kind === "mcp" && server) {
    return `mcp:${server}`;
  }
  return "";
};

/**
 * 按风格配置合并连续步骤：Codex 连续成功的 read/search → Explored；
 * Claude 连续成功的同一 MCP 服务器调用 → Called X N times。
 * 只合并成功的步骤（失败要单独常显），且至少 2 步才合并。
 */
export const mergeSteps = (
  steps: TimelineStep[],
  grouping: StepGrouping,
): TimelineStep[] => {
  const merged: TimelineStep[] = [];
  let run: ToolStep[] = [];
  let runKey = "";
  const flush = () => {
    if (run.length >= 2) {
      merged.push({
        kind: "merged",
        id: `${run[0].id}+merged`,
        mergeKind: runKey === "explored" ? "explored" : "mcp",
        server: runKey === "explored" ? undefined : run[0].call?.server,
        children: run,
        status: "success",
      });
    } else {
      merged.push(...run);
    }
    run = [];
    runKey = "";
  };
  steps.forEach((step) => {
    const key = mergeKeyOf(step, grouping);
    if (key && key === runKey) {
      run.push(step as ToolStep);
      return;
    }
    flush();
    if (key) {
      run = [step as ToolStep];
      runKey = key;
    } else {
      merged.push(step);
    }
  });
  flush();
  return merged;
};

export interface TurnSummary {
  /** 工具步骤数（合并步骤按子步骤计） */
  stepCount: number;
  commandCount: number;
  /** 成功改动的不同文件数 */
  filesChanged: number;
  /** 失败 + 中断 */
  errorCount: number;
  thinkingCount: number;
  /** 提问到本轮最后一条消息的时长；没有时间戳时用各步耗时之和 */
  durationMs?: number;
  kindCounts: Partial<Record<ToolKind, number>>;
  /** OpenCode step-finish 合计（决策 D13：摘要显示合计） */
  tokens?: number;
  costUsd?: number;
}

/** 轮内全部工具步骤（展开合并步骤） */
export const toolStepsOf = (turn: SessionTurn): ToolStep[] =>
  turn.steps.flatMap((step) =>
    step.kind === "merged" ? step.children : step.kind === "tool" ? [step] : [],
  );

const sumDefined = (values: (number | undefined)[]) => {
  const present = values.filter(
    (value): value is number => value !== undefined,
  );
  return present.length ? present.reduce((a, b) => a + b, 0) : undefined;
};

/** 折叠摘要行：`执行过程 · N 步 · M 个命令 · 改了 K 个文件 · F 个失败 · ⏱ 2m14s` */
export const summarizeTurn = (turn: SessionTurn): TurnSummary => {
  const tools = toolStepsOf(turn);
  const kindCounts: Partial<Record<ToolKind, number>> = {};
  const files = new Set<string>();
  tools.forEach((step) => {
    const kind = step.call?.kind ?? "other";
    kindCounts[kind] = (kindCounts[kind] ?? 0) + 1;
    const call = step.call;
    if (!call || isFailureStatus(step.status)) return;
    if (call.diff) {
      call.diff.files.forEach((file) => files.add(file.path));
    } else if (kind === "edit" || kind === "write") {
      files.add(call.title);
    }
  });

  const start = turn.question?.ts ?? turn.ts;
  const span =
    start !== undefined && turn.endTs !== undefined ? turn.endTs - start : 0;
  const stepDurations = tools.reduce(
    (sum, step) => sum + (step.result?.durationMs ?? 0),
    0,
  );
  const durationMs =
    span > 0 ? span : stepDurations > 0 ? stepDurations : undefined;

  return {
    stepCount: tools.length,
    commandCount: kindCounts.shell ?? 0,
    filesChanged: files.size,
    errorCount: tools.filter((step) => isFailureStatus(step.status)).length,
    thinkingCount: turn.steps.filter((step) => step.kind === "thinking").length,
    durationMs,
    kindCounts,
    tokens: sumDefined(turn.stepCosts.map((cost) => cost.tokens)),
    costUsd: sumDefined(turn.stepCosts.map((cost) => cost.costUsd)),
  };
};
