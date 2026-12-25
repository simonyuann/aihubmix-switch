//! Resolve stored usage prices from SQLite or a per-query catalog.

use crate::error::AppError;
use crate::proxy::usage::calculator::ModelPricing;
use rusqlite::{Connection, OptionalExtension};
use std::collections::{HashMap, VecDeque};
use std::str::FromStr;

mod tier;

/// Session imports can record unpriced usage for later backfill. Other readers
/// keep lookup and decimal conversion errors visible.
pub(crate) fn find_model_pricing(conn: &Connection, model_id: &str) -> Option<ModelPricing> {
    conn.find_model_pricing_row(model_id)
        .ok()
        .flatten()
        .and_then(|row| parse_pricing_row(row).ok())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PricingCandidate {
    model_id: String,
    allow_prefix_match: bool,
}

/// 直接定价查询：只认精确匹配及命名空间/版本/日期/点号标准化后的精确匹配，
/// 不走推理档位回退，也不走 `LIKE 'base-%'` 前缀匹配，避免缺失基础定价时借用邻近档位价格。
/// 也不查点号 Claude 别名：主查价里别名排在前缀之后，这里没有前缀层，查了会和实际计费的基础价不一致。
fn find_direct_model_pricing_row(
    conn: &impl PricingLookup,
    model_id: &str,
) -> Result<Option<PricingRow>, AppError> {
    let cleaned = clean_model_id_for_pricing(model_id);
    if is_placeholder_pricing_model(&cleaned) {
        return Ok(None);
    }

    let mut candidates = Vec::new();
    let mut queue = VecDeque::from([cleaned]);
    while let Some(candidate) = queue.pop_front() {
        if candidate.is_empty() || candidates.iter().any(|existing| existing == &candidate) {
            continue;
        }
        candidates.push(candidate.clone());
        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            queue.push_back(stripped);
        }
        if let Some(stripped) = strip_claude_desktop_non_anthropic_prefix(&candidate) {
            queue.push_back(stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            queue.push_back(stripped);
        }
        if candidate.starts_with("claude-")
            && candidate.contains('.')
            && strip_claude_desktop_non_anthropic_prefix(&candidate).is_none()
        {
            queue.push_back(candidate.replace('.', "-"));
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            queue.push_back(stripped);
        }
    }

    for candidate in &candidates {
        if let Some(row) = conn.exact(candidate)? {
            return Ok(Some(row));
        }
    }

    Ok(None)
}

/// 精准回填的行筛选：log 的任一模型字段归一化后与目标模型的 candidates 相交，
/// 或可按查价层的前缀规则命中目标，即视为相关。镜像 find_model_pricing_row 的
/// 匹配语义，宁可误纳（后续查价会兜底）不可漏筛。
pub(crate) struct PricingScope(Vec<PricingCandidate>);

impl PricingScope {
    pub(crate) fn for_model(model_id: &str) -> Self {
        Self(model_pricing_candidates(model_id))
    }

    pub(crate) fn matches(
        &self,
        model: &str,
        request_model: Option<&str>,
        pricing_model: Option<&str>,
    ) -> bool {
        [Some(model), request_model, pricing_model]
            .into_iter()
            .flatten()
            .any(|field| {
                model_pricing_candidates(field).iter().any(|candidate| {
                    self.0.iter().any(|target| {
                        target.model_id == candidate.model_id
                            || (candidate.allow_prefix_match
                                && should_try_pricing_prefix_match(&candidate.model_id)
                                && target
                                    .model_id
                                    .strip_prefix(candidate.model_id.as_str())
                                    .is_some_and(|rest| rest.starts_with('-')))
                    })
                })
            })
    }
}

pub(crate) fn is_placeholder_pricing_model(model_id: &str) -> bool {
    let normalized = model_id.trim().to_ascii_lowercase();
    normalized.is_empty() || matches!(normalized.as_str(), "unknown" | "null" | "none")
}

type PricingRow = (String, String, String, String);

fn pricing_columns(row: &rusqlite::Row<'_>, start: usize) -> rusqlite::Result<PricingRow> {
    Ok((
        row.get(start)?,
        row.get(start + 1)?,
        row.get(start + 2)?,
        row.get(start + 3)?,
    ))
}

pub(crate) fn parse_pricing_row(row: PricingRow) -> Result<ModelPricing, rust_decimal::Error> {
    ModelPricing::from_strings(&row.0, &row.1, &row.2, &row.3)
}

pub(crate) trait PricingLookup: Sized {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError>;
    /// Exact match against a dotted Claude row's dashed alias; see
    /// [`dotted_claude_pricing_alias`].
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError>;

    fn find_model_pricing_row(&self, model_id: &str) -> Result<Option<PricingRow>, AppError> {
        if let Some((base, tier)) = tier::split_tier_pricing_model(model_id) {
            // An explicit user price can cover additional models/tiers. Generated
            // variants are never seeded: Standard's prefix fallback cannot select
            // one of our Priority prices after its Standard row was deleted.
            if let Some(row) = self.exact(model_id)? {
                return Ok(Some(row));
            }
            let multiplier = tier::tier_price_multiplier(base, tier);
            return self
                .find_model_pricing_row(base)?
                .map(|(input, output, read, write)| {
                    let scale = |price: &str| {
                        rust_decimal::Decimal::from_str(price)
                            .map(|value| (value * multiplier).to_string())
                            .map_err(|e| AppError::Database(format!("解析服务档位价格失败: {e}")))
                    };
                    Ok((
                        scale(&input)?,
                        scale(&output)?,
                        scale(&read)?,
                        scale(&write)?,
                    ))
                })
                .transpose();
        }
        let candidates = model_pricing_candidates(model_id);
        if candidates.is_empty() {
            return Ok(None);
        }

        for candidate in &candidates {
            if let Some(row) = self.exact(&candidate.model_id)? {
                return Ok(Some(row));
            }
        }

        for candidate in &candidates {
            if candidate.allow_prefix_match && should_try_pricing_prefix_match(&candidate.model_id)
            {
                if let Some(row) = self.prefix(&candidate.model_id)? {
                    return Ok(Some(row));
                }
            }
        }

        for candidate in &candidates {
            if let Some(row) = self.dotted_claude_alias(&candidate.model_id)? {
                return Ok(Some(row));
            }
        }

        Ok(None)
    }

    /// 仅合并四项 token 单价完全一致且基础模型本身有明确价格的推理档位；
    /// 缺失基础定价、或任意一项存在自定义差价时保持独立。
    fn statistics_model(&self, model: &str) -> Result<String, AppError> {
        let targets = reasoning_tier_merge_targets(model);
        if targets.is_empty() {
            return Ok(model.to_string());
        }
        let parse = |row| parse_pricing_row(row).ok();
        let Some(pricing) = self.find_model_pricing_row(model)?.and_then(parse) else {
            return Ok(model.to_string());
        };
        for target in targets {
            if let Some(base_pricing) = find_direct_model_pricing_row(self, target)?.and_then(parse)
            {
                if pricing.input_cost_per_million == base_pricing.input_cost_per_million
                    && pricing.output_cost_per_million == base_pricing.output_cost_per_million
                    && pricing.cache_read_cost_per_million
                        == base_pricing.cache_read_cost_per_million
                    && pricing.cache_creation_cost_per_million
                        == base_pricing.cache_creation_cost_per_million
                {
                    return Ok(target.to_string());
                }
            }
        }
        Ok(model.to_string())
    }
}

/// models.dev aggregators (OpenRouter, Kilo, Vercel, ...) spell Claude versions with a
/// dot (`claude-mythos-5.2`), and importing them keeps that spelling, while Anthropic and
/// Claude Code use dashes (`claude-mythos-5-2`). Such a row answers to its dashed form,
/// but only after every real exact and prefix match has failed, so it never replaces a
/// price that already matched. Only `claude-*`: a dot is the official spelling of
/// `gpt-5.2`, `gemini-2.5` and the non-Anthropic models Claude Desktop prefixes with
/// `claude-`, mirroring the dot rule in [`model_pricing_candidates`].
fn dotted_claude_pricing_alias(model_id: &str) -> Option<String> {
    let model_id = model_id.to_ascii_lowercase();
    (model_id.starts_with("claude-")
        && model_id.contains('.')
        && strip_claude_desktop_non_anthropic_prefix(&model_id).is_none())
    .then(|| model_id.replace('.', "-"))
}

/// A statistics request owns one immutable pricing snapshot. Every reasoning
/// suffix lookup is then a hash lookup, and subsequent requests see all edits,
/// imports and transaction rollbacks without a second invalidation protocol.
pub(crate) struct PricingCatalog {
    exact: HashMap<String, PricingRow>,
    prefixes: HashMap<String, PricingRow>,
    dotted_claude_aliases: HashMap<String, PricingRow>,
}

impl PricingCatalog {
    pub(crate) fn merged_reasoning_suffixes_for_filter(
        &self,
        model: &str,
    ) -> Result<Vec<String>, AppError> {
        if self.statistics_model(model)? != model {
            return Ok(Vec::new());
        }
        let mut candidate_suffixes: Vec<String> = REASONING_EFFORT_SUFFIXES
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let tiered_probe = format!("{model}-tiered");
        if strip_statistics_tiered_suffix(&tiered_probe).is_some() {
            candidate_suffixes.push("-tiered".to_string());
            for effort in REASONING_EFFORT_SUFFIXES {
                candidate_suffixes.push(format!("-tiered{effort}"));
            }
        }
        let mut matched = Vec::new();
        for suffix in candidate_suffixes {
            let variant = format!("{model}{suffix}");
            if self.statistics_model(&variant)? == model {
                matched.push(suffix);
            }
        }
        Ok(matched)
    }

    pub(crate) fn load(conn: &Connection) -> Result<Self, AppError> {
        let mut stmt = conn.prepare(
            "SELECT model_id, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million FROM model_pricing
            ORDER BY LENGTH(model_id), rowid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, pricing_columns(row, 1)?))
        })?;
        let mut catalog = Self {
            exact: HashMap::new(),
            prefixes: HashMap::new(),
            dotted_claude_aliases: HashMap::new(),
        };
        for row in rows {
            let (model, pricing) = row?;
            let model = model.to_ascii_lowercase();
            // Rows sharing an alias have the same length, so the first by rowid wins,
            // as in the SQLite dotted alias query.
            if let Some(alias) = dotted_claude_pricing_alias(&model) {
                catalog
                    .dotted_claude_aliases
                    .entry(alias)
                    .or_insert_with(|| pricing.clone());
            }
            for (at, _) in model.match_indices('-') {
                catalog
                    .prefixes
                    .entry(model[..at].to_string())
                    .or_insert_with(|| pricing.clone());
            }
            catalog.exact.entry(model).or_insert(pricing);
        }
        Ok(catalog)
    }
}

impl PricingLookup for PricingCatalog {
    fn exact(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.exact.get(&model.to_ascii_lowercase()).cloned())
    }
    fn prefix(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self.prefixes.get(&model.to_ascii_lowercase()).cloned())
    }
    fn dotted_claude_alias(&self, model: &str) -> Result<Option<PricingRow>, AppError> {
        Ok(self
            .dotted_claude_aliases
            .get(&model.to_ascii_lowercase())
            .cloned())
    }
}

impl PricingLookup for Connection {
    fn dotted_claude_alias(&self, model_id: &str) -> Result<Option<PricingRow>, AppError> {
        let model_id = model_id.to_ascii_lowercase();
        if !model_id.starts_with("claude-") {
            return Ok(None);
        }
        let mut stmt = self.prepare(
            "SELECT model_id, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing
             WHERE model_id LIKE 'claude-%' AND instr(model_id, '.') > 0
             ORDER BY rowid",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, pricing_columns(row, 1)?))
        })?;
        for row in rows {
            let (row_model, pricing) = row?;
            if dotted_claude_pricing_alias(&row_model).as_deref() == Some(model_id.as_str()) {
                return Ok(Some(pricing));
            }
        }
        Ok(None)
    }

    fn exact(&self, model_id: &str) -> Result<Option<PricingRow>, AppError> {
        self.query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing
             WHERE model_id = ?1 COLLATE NOCASE ORDER BY rowid LIMIT 1",
            [model_id],
            |row| pricing_columns(row, 0),
        )
        .optional()
        .map_err(|e| AppError::Database(format!("查询模型定价失败: {e}")))
    }

    fn prefix(&self, model_id: &str) -> Result<Option<PricingRow>, AppError> {
        let escaped = model_id
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("{escaped}-%");
        self.query_row(
            "SELECT input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
             FROM model_pricing
             WHERE model_id LIKE ?1 ESCAPE '\\'
             ORDER BY LENGTH(model_id) ASC, rowid
             LIMIT 1",
            [pattern],
            |row| pricing_columns(row, 0),
        )
        .optional()
        .map_err(|e| AppError::Database(format!("查询模型前缀定价失败: {e}")))
    }
}

fn model_pricing_candidates(model_id: &str) -> Vec<PricingCandidate> {
    let cleaned = clean_model_id_for_pricing(model_id);
    if is_placeholder_pricing_model(&cleaned) {
        return Vec::new();
    }

    let mut candidates = Vec::new();
    let mut queue = VecDeque::from([PricingCandidate {
        model_id: cleaned,
        allow_prefix_match: true,
    }]);
    // Some gateways shorten a vendor-named model behind the vendor namespace
    // (TokenPlus `minimax/m3.1-flash` for `minimax-m3.1-flash`). Cleaning drops the
    // namespace, so rejoin it as an exact-only fallback.
    if let Some(joined) = rejoin_vendor_shorthand(model_id) {
        queue.push_back(PricingCandidate {
            model_id: joined,
            allow_prefix_match: false,
        });
    }

    while let Some(candidate) = queue.pop_front() {
        let allow_prefix_match = candidate.allow_prefix_match;
        if !push_unique_candidate(&mut candidates, candidate.clone()) {
            continue;
        }
        let candidate = candidate.model_id;
        let push_derived = |queue: &mut VecDeque<PricingCandidate>, model_id: String| {
            queue.push_back(PricingCandidate {
                model_id,
                allow_prefix_match,
            });
        };

        if let Some(stripped) = strip_known_model_namespace(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_claude_desktop_non_anthropic_prefix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_bedrock_model_version_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if candidate.starts_with("claude-")
            && candidate.contains('.')
            && strip_claude_desktop_non_anthropic_prefix(&candidate).is_none()
        {
            push_derived(&mut queue, candidate.replace('.', "-"));
        }
        if let Some(stripped) = strip_model_date_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        if let Some(stripped) = strip_reasoning_effort_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
        // Fireworks spells version dots as `p` (`accounts/fireworks/models/glm-5p3`,
        // `deepseek-v4p1-flash`); try the dotted name the pricing table uses. Exact-only,
        // so a missing dotted row never borrows a longer sibling's price by prefix.
        if let Some(dotted) = fireworks_version_dots(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: dotted,
                allow_prefix_match: false,
            });
        }
        // AGY's built-in subagents (such as browser) and native generations report
        // Gemini Flash thinking-level endpoints as `gemini-<ver>-flash-tiered`.
        // Keep the raw ID and any exact custom price; otherwise fall back only to an
        // exact `gemini-<ver>-flash` row so missing base Flash models never prefix-match
        // sibling `gemini-<ver>-flash-lite` or custom sub-tier entries.
        if let Some(stripped) = strip_gemini_flash_tiered_suffix(&candidate) {
            queue.push_back(PricingCandidate {
                model_id: stripped,
                allow_prefix_match: false,
            });
        }
        // AGY records some Hydrogen generations as `gemini-4-hydrogen-tiered[-<effort>]`.
        // FIFO keeps exact variant prices ahead of this exact-only base estimate.
        if candidate == "gemini-4-hydrogen-tiered" {
            queue.push_back(PricingCandidate {
                model_id: "gemini-4-hydrogen".to_string(),
                allow_prefix_match: false,
            });
        }
        // AGY's "Gemini 4 Hydrogen (Orchestrator)" and per-step worker alias
        // `gemini-flash-worker-agy` are the same Hydrogen worker.
        // Keep the raw ID and any exact custom price; otherwise fall back only to an
        // exact `gemini-4-hydrogen` row.
        if matches!(
            candidate.as_str(),
            "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy"
        ) {
            queue.push_back(PricingCandidate {
                model_id: "gemini-4-hydrogen".to_string(),
                allow_prefix_match: false,
            });
        }
        // AGY records "Claude Opus 4.6 (Thinking)" as `claude-opus-4.6-thinking`. Extended
        // thinking is billed at the model's own rates, so price it exactly like the base
        // Claude ID, including the usual short-ID-to-dated-row match (Sonnet 4.5 only has a
        // dated row). Only Claude: other `-thinking` IDs (such as `kimi-k2-thinking`) are
        // separately priced models.
        if let Some(stripped) = strip_claude_thinking_suffix(&candidate) {
            push_derived(&mut queue, stripped);
        }
    }

    candidates
}

pub(crate) fn codex_pricing_model(model: &str) -> String {
    let model = clean_model_id_for_pricing(model);
    let model = strip_reasoning_effort_suffix(&model).unwrap_or(model);
    strip_model_date_suffix(&model).unwrap_or(model)
}

fn clean_model_id_for_pricing(model_id: &str) -> String {
    let normalized = model_id
        .rsplit_once('/')
        .map_or(model_id, |(_, r)| r)
        .split(':')
        .next()
        .unwrap_or(model_id)
        .trim()
        .replace('@', "-")
        .to_ascii_lowercase();

    normalized
        .trim_end_matches(crate::claude_desktop_config::ONE_M_CONTEXT_MARKER)
        .trim()
        .to_string()
}

fn push_unique_candidate(
    candidates: &mut Vec<PricingCandidate>,
    candidate: PricingCandidate,
) -> bool {
    if candidate.model_id.is_empty() {
        return false;
    }
    if let Some(existing) = candidates
        .iter_mut()
        .find(|existing| existing.model_id == candidate.model_id)
    {
        if !existing.allow_prefix_match && candidate.allow_prefix_match {
            existing.allow_prefix_match = true;
            return true;
        }
        return false;
    }
    candidates.push(candidate);
    true
}

fn strip_known_model_namespace(model_id: &str) -> Option<String> {
    if let Some(pos) = model_id.rfind("claude-") {
        if pos > 0 {
            return Some(model_id[pos..].to_string());
        }
    }

    for marker in [
        "openai.",
        "anthropic.",
        "google.",
        "moonshot.",
        "moonshotai.",
        "bedrock.",
        "global.",
    ] {
        if let Some(stripped) = model_id.strip_prefix(marker) {
            return Some(stripped.to_string());
        }
    }

    None
}

fn strip_claude_desktop_non_anthropic_prefix(model_id: &str) -> Option<String> {
    const NON_ANTHROPIC_MARKERS: &[&str] = &[
        "abab",
        "ark-code",
        "arctic",
        "astron",
        "codex",
        "command-r",
        "deepseek",
        "doubao",
        "ernie",
        "gemini",
        "gemma",
        "glm",
        "gpt",
        "grok",
        "hermes",
        "hy3",
        "hunyuan",
        "jamba",
        "kimi",
        "lfm",
        "llama",
        "longcat",
        "mercury",
        "mimo",
        "minimax",
        "mistral",
        "mixtral",
        "moonshot",
        "nemotron",
        "nova-",
        "openai",
        "qianfan",
        "qwen",
        "seed-",
        "solar",
        "stepfun",
    ];

    let rest = model_id.strip_prefix("claude-")?;
    NON_ANTHROPIC_MARKERS
        .iter()
        .any(|marker| rest.starts_with(marker))
        .then(|| rest.to_string())
}

fn strip_bedrock_model_version_suffix(model_id: &str) -> Option<String> {
    let (base, suffix) = model_id.rsplit_once("-v")?;
    (!base.is_empty() && !suffix.is_empty() && suffix.chars().all(|c| c.is_ascii_digit()))
        .then(|| base.to_string())
}

fn strip_model_date_suffix(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    if bytes.len() > 11 {
        let start = bytes.len() - 11;
        let suffix = &bytes[start..];
        let is_iso_date = suffix[0] == b'-'
            && suffix[1..5].iter().all(|b| b.is_ascii_digit())
            && suffix[5] == b'-'
            && suffix[6..8].iter().all(|b| b.is_ascii_digit())
            && suffix[8] == b'-'
            && suffix[9..11].iter().all(|b| b.is_ascii_digit());
        if is_iso_date {
            return Some(model_id[..start].to_string());
        }
    }

    let (base, suffix) = model_id.rsplit_once('-')?;
    if base.is_empty() || !suffix.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    // 8 位 YYYYMMDD（如 -20250615；OpenAI / Claude / 通义千问等）。
    if suffix.len() == 8 {
        return Some(base.to_string());
    }
    // 6 位 YYMMDD（如 -260628；火山方舟 doubao-seed-*、部分国产厂商）。
    // 6 位比 8 位更易误伤非日期尾巴（如 -123456 的版本号），故额外校验
    // 月 01-12、日 01-31 才剥离；剥不动时退回 None 由上层精确匹配兜底。
    if suffix.len() == 6 {
        let month: u32 = suffix[2..4].parse().unwrap_or(0);
        let day: u32 = suffix[4..6].parse().unwrap_or(0);
        if (1..=12).contains(&month) && (1..=31).contains(&day) {
            return Some(base.to_string());
        }
    }
    None
}

const REASONING_EFFORT_SUFFIXES: &[&str] = &["-minimal", "-low", "-medium", "-high", "-xhigh"];

fn strip_ascii_case_insensitive_suffix<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() <= suffix.len() {
        return None;
    }
    let split = s.len() - suffix.len();
    if !s.is_char_boundary(split) {
        return None;
    }
    s[split..]
        .eq_ignore_ascii_case(suffix)
        .then_some(&s[..split])
}

fn strip_reasoning_effort_suffix(model_id: &str) -> Option<String> {
    for suffix in REASONING_EFFORT_SUFFIXES {
        if let Some(stripped) = strip_ascii_case_insensitive_suffix(model_id, suffix) {
            return Some(stripped.to_string());
        }
    }
    None
}

fn strip_statistics_tiered_suffix(model_id: &str) -> Option<&str> {
    let stripped = strip_ascii_case_insensitive_suffix(model_id, "-tiered")?;
    let tail = model_id.rsplit_once('/').map_or(model_id, |(_, r)| r);
    let lower_tail = tail.to_ascii_lowercase();
    let normalized_tail = strip_known_model_namespace(&lower_tail).unwrap_or(lower_tail);
    let is_known_tiered = normalized_tail == "gemini-4-hydrogen-tiered"
        || strip_gemini_flash_tiered_suffix(&normalized_tail).is_some();
    is_known_tiered.then_some(stripped)
}

fn reasoning_tier_merge_targets(model_id: &str) -> Vec<&str> {
    let mut targets = Vec::new();
    let after_effort = REASONING_EFFORT_SUFFIXES
        .iter()
        .find_map(|suffix| strip_ascii_case_insensitive_suffix(model_id, suffix));
    if let Some(base_after_effort) = after_effort {
        if let Some(base_after_tiered) = strip_statistics_tiered_suffix(base_after_effort) {
            targets.push(base_after_tiered);
        }
        targets.push(base_after_effort);
    } else if let Some(base_after_tiered) = strip_statistics_tiered_suffix(model_id) {
        targets.push(base_after_tiered);
    }
    targets
}

fn strip_gemini_flash_tiered_suffix(model_id: &str) -> Option<String> {
    let version = model_id
        .strip_prefix("gemini-")?
        .strip_suffix("-flash-tiered")?;
    (!version.is_empty()
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then(|| format!("gemini-{version}-flash"))
}

/// Vendor namespaces whose gateways drop the vendor name from the model
/// (`minimax/m3.1-flash`), while the pricing rows keep it (`minimax-m3.1-flash`).
const VENDOR_SHORTHAND_NAMESPACES: &[&str] = &["minimax"];

fn rejoin_vendor_shorthand(model_id: &str) -> Option<String> {
    let (namespace, rest) = model_id.trim().rsplit_once('/')?;
    let vendor = namespace.rsplit('/').next()?.trim().to_ascii_lowercase();
    if !VENDOR_SHORTHAND_NAMESPACES.contains(&vendor.as_str()) {
        return None;
    }
    let rest = rest.trim();
    if rest.is_empty() || rest.to_ascii_lowercase().starts_with(&vendor) {
        return None;
    }
    Some(clean_model_id_for_pricing(&format!("{vendor}-{rest}")))
}

/// `glm-5p3` -> `glm-5.3`: replaces each `p` sitting between two digits.
fn fireworks_version_dots(model_id: &str) -> Option<String> {
    let bytes = model_id.as_bytes();
    let mut changed = false;
    let dotted: String = model_id
        .char_indices()
        .map(|(i, ch)| {
            let is_version_dot = ch == 'p'
                && i > 0
                && bytes[i - 1].is_ascii_digit()
                && bytes.get(i + 1).is_some_and(u8::is_ascii_digit);
            if is_version_dot {
                changed = true;
                '.'
            } else {
                ch
            }
        })
        .collect();
    changed.then_some(dotted)
}

fn strip_claude_thinking_suffix(model_id: &str) -> Option<String> {
    if !model_id.starts_with("claude-")
        || strip_claude_desktop_non_anthropic_prefix(model_id).is_some()
    {
        return None;
    }
    let base = model_id.strip_suffix("-thinking")?;
    (base.len() > "claude-".len()).then(|| base.to_string())
}

fn should_try_pricing_prefix_match(model_id: &str) -> bool {
    if matches!(
        model_id,
        "gemini-4-hydrogen-tiered" | "gemini-4-hydrogen-orchestrator" | "gemini-flash-worker-agy"
    ) || strip_gemini_flash_tiered_suffix(model_id).is_some()
    {
        return false;
    }

    let dash_count = model_id.matches('-').count();

    if model_id.starts_with("claude-") {
        return dash_count >= 3;
    }

    if ["o1", "o3", "o4", "o5"]
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
    {
        return dash_count >= 1;
    }

    const PREFIX_MATCH_FAMILIES: &[&str] = &[
        "gpt-",
        "gemini-",
        "deepseek-",
        "qwen-",
        "glm-",
        "kimi-",
        "minimax-",
    ];

    PREFIX_MATCH_FAMILIES
        .iter()
        .any(|prefix| model_id.starts_with(prefix))
        && dash_count >= 2
}

#[cfg(test)]
mod tests;
