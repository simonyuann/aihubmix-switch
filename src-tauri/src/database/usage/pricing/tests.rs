use super::*;
use crate::database::{lock_conn, Database};
use rusqlite::params;

#[test]
fn cached_tier_price_follows_overrides_and_rejects_invalid_rows() -> Result<(), AppError> {
    let db = Database::memory()?;
    let tier = "fixture:service-tier=priority";
    assert!(db.cached_model_pricing(tier)?.is_none());
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million,
            output_cost_per_million) VALUES ('fixture', 'base', '3', '4')",
        [],
    )?;
    let input = || -> Result<_, AppError> {
        Ok(db
            .cached_model_pricing(tier)?
            .unwrap()
            .input_cost_per_million)
    };
    assert_eq!(input()?, rust_decimal::Decimal::from(6));
    lock_conn!(db.conn).execute(
        "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million,
            output_cost_per_million) VALUES (?1, 'custom', '9', '8')",
        [tier],
    )?;
    assert_eq!(input()?, rust_decimal::Decimal::from(9));
    {
        let conn = lock_conn!(db.conn);
        conn.execute(
            "UPDATE model_pricing SET input_cost_per_million = 'invalid' WHERE model_id = ?1",
            [tier],
        )?;
        assert!(find_model_pricing(&conn, tier).is_none());
    }
    assert!(db.cached_model_pricing(tier).is_err());
    lock_conn!(db.conn).execute("DELETE FROM model_pricing WHERE model_id = ?1", [tier])?;
    assert_eq!(input()?, rust_decimal::Decimal::from(6));
    Ok(())
}

#[test]
fn test_strip_model_date_suffix_is_utf8_safe() {
    assert_eq!(
        strip_model_date_suffix("模型-2026-05-14").as_deref(),
        Some("模型")
    );
    assert_eq!(strip_model_date_suffix("abc🚀12345678"), None);
}

#[test]
fn test_strip_model_date_suffix_handles_six_digit_yymmdd() {
    // 火山方舟 6 位 YYMMDD 后缀应被剥离（doubao 全系都用这种格式）。
    assert_eq!(
        strip_model_date_suffix("doubao-seed-2-1-pro-260628").as_deref(),
        Some("doubao-seed-2-1-pro")
    );
    assert_eq!(
        strip_model_date_suffix("doubao-seed-1-6-250615").as_deref(),
        Some("doubao-seed-1-6")
    );
    // 8 位 YYYYMMDD 仍照旧剥离。
    assert_eq!(
        strip_model_date_suffix("claude-3-5-sonnet-20241022").as_deref(),
        Some("claude-3-5-sonnet")
    );
    // 月/日非法的 6 位尾巴（版本号等）不剥离，避免误伤。
    assert_eq!(strip_model_date_suffix("foo-bar-123456"), None); // 月=34
    assert_eq!(strip_model_date_suffix("widget-209900"), None); // 月=99
    assert_eq!(strip_model_date_suffix("gizmo-251200"), None); // 日=00
}

#[test]
fn test_pricing_resolves_volcengine_dated_model_to_bare_seed_row() -> Result<(), AppError> {
    // 回归：火山真实用量带 6 位日期后缀（doubao-seed-2-1-pro-260628），
    // 必须能归一化命中定价表里的裸名 seed 行（doubao-seed-2-1-pro），否则成本显示 $0。
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    conn.execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('doubao-seed-2-1-pro', 'Doubao Seed 2.1 Pro', '0.84', '4.2', '0.17', '0')",
        [],
    )?;

    let row = conn.find_model_pricing_row("doubao-seed-2-1-pro-260628")?;
    assert!(
        row.is_some(),
        "带日期的火山模型应通过 6 位日期剥离命中裸名定价行"
    );
    let (input, output, ..) = row.unwrap();
    assert_eq!(input, "0.84");
    assert_eq!(output, "4.2");

    Ok(())
}

#[test]
fn test_pricing_lookup_matches_custom_rows_with_uppercase_model_id() -> Result<(), AppError> {
    // 回归 #8413：自定义定价常按界面显示名原样入库（如 GLM-5.3-Flash-EXL3），
    // 而查价候选会被 clean_model_id_for_pricing 小写归一化；若精确匹配大小写
    // 敏感，这类行永远命中不了，成本恒为 0。查价必须大小写不敏感。
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    conn.execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES ('GLM-5.3-Flash-EXL3', 'GLM-5.3-Flash-EXL3', '1.4', '4.4', '0.26', '0')",
        [],
    )?;

    let row = conn.find_model_pricing_row("GLM-5.3-Flash-EXL3")?;
    assert!(row.is_some(), "小写候选应能命中按大写入库的自定义定价行");
    let (input, output, ..) = row.unwrap();
    assert_eq!(input, "1.4");
    assert_eq!(output, "4.4");

    Ok(())
}

#[test]
fn test_prefix_pricing_does_not_match_short_base_model_to_variant() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    conn.execute("DELETE FROM model_pricing WHERE model_id LIKE 'gpt-5%'", [])?;
    for (model_id, display_name) in [("gpt-5-mini", "GPT-5 Mini"), ("gpt-5-pro", "GPT-5 Pro")] {
        conn.execute(
            "INSERT INTO model_pricing (
                    model_id, display_name, input_cost_per_million, output_cost_per_million,
                    cache_read_cost_per_million, cache_creation_cost_per_million
                ) VALUES (?1, ?2, '1', '2', '0', '0')",
            params![model_id, display_name],
        )?;
    }

    let result = conn.find_model_pricing_row("gpt-5")?;
    assert!(
        result.is_none(),
        "缺少 gpt-5 基础定价时，不应前缀误匹配到 gpt-5-mini/gpt-5-pro"
    );

    Ok(())
}

#[test]
fn test_hydrogen_orchestrator_pricing_preserves_exact_overrides() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    let base = conn.find_model_pricing_row("gemini-4-hydrogen")?;
    assert!(base.is_some());
    for model in [
        "gemini-4-hydrogen-orchestrator",
        "google/GEMINI-4-HYDROGEN-ORCHESTRATOR",
        "google.gemini-4-hydrogen-orchestrator:free",
        "gemini-4-hydrogen-orchestrator-high",
    ] {
        assert_eq!(conn.find_model_pricing_row(model)?, base, "{model}");
    }
    // Orchestrator is a known Hydrogen variant, not a suffix to strip from any model.
    for model in [
        "gemini-4-carbon-orchestrator",
        "gemini-4-hydrogen-orchestrator-preview",
        "orchestrator-carbon",
    ] {
        assert!(conn.find_model_pricing_row(model)?.is_none(), "{model}");
    }

    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-orchestrator',
             'Custom Hydrogen Orchestrator', '3', '12', '0.2', '0')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("gemini-4-hydrogen-orchestrator")?,
        Some(("3".into(), "12".into(), "0.2".into(), "0".into()))
    );
    // A custom per-effort entry must also win over both fallback prices.
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-orchestrator-high',
             'Custom Hydrogen Orchestrator High', '4', '16', '0.3', '0')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("gemini-4-hydrogen-orchestrator-high")?,
        Some(("4".into(), "16".into(), "0.3".into(), "0".into()))
    );
    Ok(())
}

#[test]
fn test_hydrogen_tiered_pricing_preserves_exact_overrides() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    let base = conn.find_model_pricing_row("gemini-4-hydrogen")?;
    assert!(base.is_some());
    for model in [
        "gemini-4-hydrogen-tiered",
        "gemini-4-hydrogen-tiered-high",
        "gemini-4-hydrogen-tiered-medium",
        "gemini-4-hydrogen-tiered-low",
        "gemini-4-hydrogen-tiered-xhigh",
        "models/gemini-4-hydrogen-tiered-high",
        "google/GEMINI-4-HYDROGEN-TIERED-HIGH",
        "google.gemini-4-hydrogen-tiered-high:free",
        "claude-gemini-4-hydrogen-tiered-high",
        "gemini-4-hydrogen-tiered-high-2026-11-18",
    ] {
        assert_eq!(conn.find_model_pricing_row(model)?, base, "{model}");
    }
    for model in [
        "gemini-4-hydrogen-tiered-preview",
        "gemini-4-carbon-tiered-high",
        "gemini-4-argon-tiered-high",
        "custom-tiered-high",
    ] {
        assert!(conn.find_model_pricing_row(model)?.is_none(), "{model}");
    }

    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-tiered-high',
             'Custom Hydrogen Tiered High', '3', '12', '0.2', '0')",
        [],
    )?;
    for model in [
        "gemini-4-hydrogen-tiered-high",
        "google.gemini-4-hydrogen-tiered-high",
        "claude-gemini-4-hydrogen-tiered-high",
    ] {
        assert_eq!(
            conn.find_model_pricing_row(model)?,
            Some(("3".into(), "12".into(), "0.2".into(), "0".into())),
            "{model}"
        );
    }
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-tiered',
             'Custom Hydrogen Tiered', '2', '10', '0.1', '0')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("gemini-4-hydrogen-tiered-high")?,
        Some(("3".into(), "12".into(), "0.2".into(), "0".into()))
    );
    assert_eq!(
        conn.find_model_pricing_row("gemini-4-hydrogen-tiered-medium")?,
        Some(("2".into(), "10".into(), "0.1".into(), "0".into()))
    );
    conn.execute(
        "DELETE FROM model_pricing WHERE model_id IN
             ('gemini-4-hydrogen', 'gemini-4-hydrogen-tiered', 'gemini-4-hydrogen-tiered-high')",
        [],
    )?;
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-preview',
             'Custom Hydrogen Preview', '4', '16', '0.3', '0')",
        [],
    )?;
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-hydrogen-tiered-low',
             'Custom Hydrogen Tiered Low', '1', '5', '0.1', '0')",
        [],
    )?;
    // A missing exact base must not borrow a preview or another tier's price.
    assert!(conn
        .find_model_pricing_row("gemini-4-hydrogen-tiered-high")?
        .is_none());
    Ok(())
}

#[test]
fn test_claude_thinking_pricing_matches_base_model() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    let opus = conn.find_model_pricing_row("claude-opus-4-6")?;
    let sonnet = conn.find_model_pricing_row("claude-sonnet-4-6")?;
    assert!(opus.is_some() && sonnet.is_some());
    for model in [
        "claude-opus-4.6-thinking",
        "claude-opus-4-6-thinking",
        "models/claude-opus-4.6-thinking",
        "anthropic.claude-opus-4-6-thinking",
    ] {
        assert_eq!(conn.find_model_pricing_row(model)?, opus, "{model}");
    }
    for model in ["claude-sonnet-4.6-thinking", "claude-sonnet-4-6-thinking"] {
        assert_eq!(conn.find_model_pricing_row(model)?, sonnet, "{model}");
    }
    // A thinking variant resolves exactly like its base ID, including bases that only
    // have a dated row (short ID -> dated row is the normal Claude lookup).
    for base in [
        "claude-opus-4-1",
        "claude-opus-4-5",
        "claude-opus-4-6",
        "claude-opus-4-8",
        "claude-opus-5-5",
        "claude-sonnet-4-5",
        "claude-sonnet-4-6",
        "claude-haiku-4-5",
    ] {
        let expected = conn.find_model_pricing_row(base)?;
        assert!(expected.is_some(), "{base}");
        let dotted = format!("{}.{}", &base[..base.len() - 2], &base[base.len() - 1..]);
        for model in [format!("{base}-thinking"), format!("{dotted}-thinking")] {
            assert_eq!(conn.find_model_pricing_row(&model)?, expected, "{model}");
        }
    }

    // Other `-thinking` models are separately priced; never strip them to a base ID.
    let kimi_thinking = conn.exact("kimi-k2-thinking")?;
    assert!(kimi_thinking.is_some());
    assert_ne!(kimi_thinking, conn.exact("kimi-k2")?);
    for model in ["kimi-k2-thinking", "claude-kimi-k2-thinking"] {
        assert_eq!(
            conn.find_model_pricing_row(model)?,
            kimi_thinking,
            "{model}"
        );
    }
    assert_eq!(
        strip_claude_thinking_suffix("claude-kimi-k2-thinking"),
        None
    );
    assert_eq!(strip_claude_thinking_suffix("claude-thinking"), None);

    // An exact custom thinking price still wins over the base estimate.
    conn.execute(
        "INSERT INTO model_pricing VALUES ('claude-opus-4-6-thinking',
             'Custom Opus 4.6 Thinking', '9', '45', '0.9', '11.25')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("claude-opus-4.6-thinking")?,
        Some(("9".into(), "45".into(), "0.9".into(), "11.25".into()))
    );

    // Unknown Claude versions stay unpriced instead of borrowing another family's price.
    assert!(conn
        .find_model_pricing_row("claude-opus-9-9-thinking")?
        .is_none());
    Ok(())
}

#[test]
fn test_gemini_flash_tiered_pricing_preserves_exact_overrides() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    let base_38 = conn.find_model_pricing_row("gemini-3.8-flash")?;
    let base_37 = conn.find_model_pricing_row("gemini-3.7-flash")?;
    assert!(base_38.is_some());
    assert!(base_37.is_some());
    // Built-in seeds contain `gemini-3.1-flash-lite` (no `gemini-3.1-flash`) and
    // `gemini-3-flash-preview` (no `gemini-3-flash`); verify they exist before
    // asserting that `-tiered` never prefix-matches across sub-tiers or previews.
    assert!(conn
        .find_model_pricing_row("gemini-3.1-flash-lite")?
        .is_some());
    assert!(conn
        .find_model_pricing_row("gemini-3-flash-preview")?
        .is_some());

    for model in [
        "gemini-3.8-flash-tiered",
        "models/gemini-3.8-flash-tiered",
        "google/GEMINI-3.8-FLASH-TIERED",
        "google.gemini-3.8-flash-tiered:free",
        "gemini-3.8-flash@tiered",
        "gemini-3.8-flash-tiered-high",
        "gemini-3.8-flash-tiered-2026-09-02",
        "claude-gemini-3.8-flash-tiered",
    ] {
        assert_eq!(conn.find_model_pricing_row(model)?, base_38, "{model}");
    }
    for model in ["gemini-3.7-flash-tiered", "models/gemini-3.7-flash-tiered"] {
        assert_eq!(conn.find_model_pricing_row(model)?, base_37, "{model}");
    }

    // `-tiered` is a Gemini Flash endpoint suffix, not a generic suffix for other families,
    // and must not prefix-match `gemini-3.1-flash-lite` or `-preview` when the exact base
    // `gemini-<ver>-flash` entry is absent.
    for model in [
        "gemini-3.1-flash-tiered",
        "models/gemini-3.1-flash-tiered",
        "claude-gemini-3.1-flash-tiered",
        "gemini-3.1-flash-tiered-high",
        "gemini-3.1-flash-tiered-2026-09-02",
        "gemini-3-flash-tiered",
        "gemini-4-argon-tiered",
        "gemini-3.1-pro-tiered",
        "gemini-3.5-flash-lite-tiered",
        "gemini-3.8-flash-tiered-preview",
        "gemini-pro-flash-tiered",
        "gemini-.8-flash-tiered",
        "gemini-3.-flash-tiered",
        "gemini--flash-tiered",
        "gemini-3..8-flash-tiered",
        "step-3.7-flash-tiered",
        "custom-flash-tiered",
        "gemini-3.8-flash-n",
    ] {
        assert!(conn.find_model_pricing_row(model)?.is_none(), "{model}");
    }

    // Deleting an existing base Flash row or adding only a sub-tier row must also
    // stay unpriced rather than falling into `LIKE 'gemini-<ver>-flash-%'`.
    conn.execute(
        "DELETE FROM model_pricing WHERE model_id = 'gemini-3.5-flash'",
        [],
    )?;
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-3.9-flash-low',
             'Custom Gemini 3.9 Flash Low', '0.2', '1.0', '0.02', '0')",
        [],
    )?;
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-3.9-flash-tiered-low',
             'Custom Gemini 3.9 Flash Tiered Low', '0.4', '2.0', '0.04', '0')",
        [],
    )?;
    assert!(conn
        .find_model_pricing_row("gemini-3.5-flash-lite")?
        .is_some());
    assert!(conn
        .find_model_pricing_row("gemini-3.5-flash-tiered")?
        .is_none());
    assert!(conn
        .find_model_pricing_row("gemini-3.9-flash-tiered")?
        .is_none());
    assert!(conn
        .find_model_pricing_row("models/gemini-3.9-flash-tiered")?
        .is_none());
    assert!(conn
        .find_model_pricing_row("gemini-3.9-flash-tiered-high")?
        .is_none());
    assert_eq!(
        conn.find_model_pricing_row("gemini-3.9-flash-tiered-low")?,
        Some(("0.4".into(), "2.0".into(), "0.04".into(), "0".into()))
    );

    // Single-integer major versions still match when an exact `gemini-<major>-flash` row exists.
    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-4-flash',
             'Custom Gemini 4 Flash', '1', '5', '0.1', '0')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("gemini-4-flash-tiered")?,
        Some(("1".into(), "5".into(), "0.1".into(), "0".into()))
    );

    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-3.8-flash-tiered',
             'Custom Gemini 3.8 Flash Tiered', '2', '8', '0.2', '0')",
        [],
    )?;
    for model in [
        "gemini-3.8-flash-tiered",
        "models/gemini-3.8-flash-tiered",
        "google.gemini-3.8-flash-tiered:free",
        "claude-gemini-3.8-flash-tiered",
        "gemini-3.8-flash-tiered-high",
        "google.gemini-3.8-flash-tiered-high",
    ] {
        assert_eq!(
            conn.find_model_pricing_row(model)?,
            Some(("2".into(), "8".into(), "0.2".into(), "0".into())),
            "{model}"
        );
    }
    assert_eq!(
        conn.find_model_pricing_row("gemini-3.7-flash-tiered")?,
        base_37
    );

    conn.execute(
        "INSERT INTO model_pricing VALUES ('gemini-3.8-flash-tiered-high',
             'Custom Gemini 3.8 Flash Tiered High', '3', '12', '0.3', '0')",
        [],
    )?;
    for model in [
        "gemini-3.8-flash-tiered-high",
        "models/gemini-3.8-flash-tiered-high",
        "google.gemini-3.8-flash-tiered-high:free",
        "claude-gemini-3.8-flash-tiered-high",
        "bedrock.google.gemini-3.8-flash-tiered-high-v1:0",
    ] {
        assert_eq!(
            conn.find_model_pricing_row(model)?,
            Some(("3".into(), "12".into(), "0.3".into(), "0".into())),
            "{model}"
        );
    }
    assert_eq!(
        conn.find_model_pricing_row("google.gemini-3.8-flash-tiered-low")?,
        Some(("2".into(), "8".into(), "0.2".into(), "0".into()))
    );
    Ok(())
}

#[test]
fn test_model_pricing_matching() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    // 准备额外定价数据，覆盖前缀/后缀清洗场景
    conn.execute(
        "INSERT OR REPLACE INTO model_pricing (
                model_id, display_name, input_cost_per_million, output_cost_per_million,
                cache_read_cost_per_million, cache_creation_cost_per_million
            ) VALUES (?, ?, ?, ?, ?, ?)",
        params![
            "claude-haiku-4.5",
            "Claude Haiku 4.5",
            "1.0",
            "2.0",
            "0.0",
            "0.0"
        ],
    )?;

    // 测试精确匹配（seed_model_pricing 已预置 claude-sonnet-4-5-20250929）
    let result = conn.find_model_pricing_row("claude-sonnet-4-5-20250929")?;
    assert!(
        result.is_some(),
        "应该能精确匹配 claude-sonnet-4-5-20250929"
    );

    // 清洗：去除前缀和冒号后缀
    let result = conn.find_model_pricing_row("anthropic/claude-haiku-4.5")?;
    assert!(
        result.is_some(),
        "带前缀的模型 anthropic/claude-haiku-4.5 应能匹配到 claude-haiku-4.5"
    );
    let result = conn.find_model_pricing_row("moonshotai/kimi-k2-0905:exa")?;
    assert!(
        result.is_some(),
        "带前缀+冒号后缀的模型应清洗后匹配到 kimi-k2-0905"
    );

    // 清洗：@ 替换为 -（seed_model_pricing 已预置 gpt-5.2-codex-low）
    let result = conn.find_model_pricing_row("gpt-5.2-codex@low")?;
    assert!(
        result.is_some(),
        "带 @ 分隔符的模型 gpt-5.2-codex@low 应能匹配到 gpt-5.2-codex-low"
    );
    let result = conn.find_model_pricing_row("OpenAI/GPT-5.5@HIGH")?;
    assert!(
        result.is_some(),
        "大小写混合的 GPT-5.5 模型应能归一化匹配到 gpt-5.5-high"
    );
    let result = conn.find_model_pricing_row("OpenAI/GPT-5.5-2026-05-14")?;
    assert!(
        result.is_some(),
        "OpenAI 日期后缀模型应能回退到 gpt-5.5 基础定价"
    );
    let result = conn.find_model_pricing_row("google/gemini-3-pro-preview-20260514")?;
    assert!(
        result.is_some(),
        "Gemini 日期后缀模型应能回退到 gemini-3-pro-preview 基础定价"
    );

    // Claude Desktop route 短 ID：应通过前缀匹配到带日期的定价
    let result = conn.find_model_pricing_row("claude-haiku-4-5")?;
    assert!(
        result.is_some(),
        "Claude Desktop 短路由 claude-haiku-4-5 应能匹配到 claude-haiku-4-5-20251001"
    );
    let result = conn.find_model_pricing_row("anthropic/claude-opus-4.8")?;
    assert!(
        result.is_some(),
        "聚合商点号格式 anthropic/claude-opus-4.8 应能匹配到 claude-opus-4-8"
    );

    // Claude Desktop 旧版/异常包装的非 Anthropic route：claude-gpt-5.5 → gpt-5.5
    let result = conn.find_model_pricing_row("claude-gpt-5.5")?;
    assert!(
        result.is_some(),
        "带 claude- 包装的非 Anthropic 模型应能剥离后匹配到真实模型定价"
    );

    // Bedrock/Vertex 常见形态：provider 前缀 + -vN 后缀 + :0 修饰
    let result = conn.find_model_pricing_row("global.anthropic.claude-haiku-4-5-20251001-v1:0")?;
    assert!(
        result.is_some(),
        "Bedrock/Vertex 风格 Claude 模型 ID 应能归一化到基础 Claude 模型定价"
    );
    let result = conn.find_model_pricing_row("global.anthropic.claude-opus-4-8-v1:0")?;
    assert!(
        result.is_some(),
        "Bedrock 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
    );
    let result = conn.find_model_pricing_row("claude-opus-4-8@20260527")?;
    assert!(
        result.is_some(),
        "Vertex 风格 Claude Opus 4.8 模型 ID 应能归一化到基础 Claude 模型定价"
    );

    // Reasoning effort 后缀：没有专门价格时回退到基础模型
    let result = conn.find_model_pricing_row("gpt-5.4@low")?;
    assert!(
        result.is_some(),
        "缺少专门 effort 价格时应回退到 gpt-5.4 基础模型定价"
    );

    // Kimi Code 是订阅/额度模型，不应伪装成公开按 token 计费模型
    let result = conn.find_model_pricing_row("kimi-for-coding")?;
    assert!(result.is_none(), "kimi-for-coding 没有固定 token 单价");

    // 测试不存在的模型
    let result = conn.find_model_pricing_row("unknown-model-123")?;
    assert!(result.is_none(), "不应该匹配不存在的模型");

    Ok(())
}

#[test]
fn test_reasoning_statistics_require_equal_prices_and_known_base() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    conn.execute(
        "INSERT OR REPLACE INTO model_pricing VALUES
            ('gemini-3.8-flash', 'Flash', '0.75', '3.75', '0.075', '0'),
            ('gemini-3.8-flash-high', 'High', '0.750', '3.750', '0.0750', '0.0'),
            ('gemini-3.8-flash-low', 'Low', '0.75', '3.75', '0.15', '0'),
            ('gemini-3.8-flash-minimal', 'Minimal', '0.75', '3.75', '0.075', '1'),
            ('gemini-9-pro-low', 'Nine Low', '1', '5', '0.1', '0'),
            ('gemini-9-pro-high', 'Nine High', '2', '10', '0.2', '0'),
            ('claude-opus-5-5', 'Opus', '4', '20', '0.2', '5')",
        [],
    )?;

    for (model, expected) in [
        ("gemini-3.8-flash-high", "gemini-3.8-flash"),
        ("gemini-3.8-flash-medium", "gemini-3.8-flash"),
        ("gemini-3.8-flash-tiered", "gemini-3.8-flash"),
        ("gemini-3.8-flash-tiered-high", "gemini-3.8-flash"),
        ("models/gemini-3.8-flash-tiered", "models/gemini-3.8-flash"),
        ("google/GEMINI-3.8-FLASH-TIERED", "google/GEMINI-3.8-FLASH"),
        ("gemini-4-hydrogen-high", "gemini-4-hydrogen"),
        ("gemini-4-hydrogen-tiered", "gemini-4-hydrogen"),
        ("gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen"),
        (
            "models/gemini-4-hydrogen-tiered-HIGH",
            "models/gemini-4-hydrogen",
        ),
        ("gemini-4-neon-high", "gemini-4-neon"),
        ("gemini-4-neon-xhigh", "gemini-4-neon"),
        ("claude-opus-5.5-medium", "claude-opus-5.5"),
        ("GPT-5.5-HIGH", "GPT-5.5"),
    ] {
        assert_eq!(conn.statistics_model(model)?, expected, "{model}");
    }

    // 缺失基础模型定价（gemini-9-pro、devstral、magistral、gemini-3.1-flash）绝不能通过前缀匹配合并；
    // 自定义差价、Flash Lite 与未知模型同样保持独立。
    for model in [
        "gemini-3.8-flash-low",
        "gemini-3.8-flash-minimal",
        "gemini-9-pro-low",
        "gemini-9-pro-medium",
        "gemini-9-pro-high",
        "devstral-medium",
        "magistral-medium",
        "missing-high",
        "gemini-3.5-flash-lite",
        "gemini-3.1-flash-tiered",
        "custom-tiered",
    ] {
        assert_eq!(conn.statistics_model(model)?, model, "{model}");
    }

    // 输入或输出差价同样不能合并。
    for column in ["input_cost_per_million", "output_cost_per_million"] {
        conn.execute(
            &format!(
                "UPDATE model_pricing SET {column} = '99' WHERE model_id = 'gemini-3.8-flash-high'"
            ),
            [],
        )?;
        assert_eq!(
            conn.statistics_model("gemini-3.8-flash-high")?,
            "gemini-3.8-flash-high"
        );
        conn.execute(
            "UPDATE model_pricing SET input_cost_per_million = '0.75', output_cost_per_million = '3.75' WHERE model_id = 'gemini-3.8-flash-high'",
            [],
        )?;
    }

    // 为 `-tiered` 单独配置差价后，`-tiered` 保持独立，`-tiered-high` 只合并到 `-tiered`。
    conn.execute(
        "INSERT OR REPLACE INTO model_pricing VALUES
            ('gemini-4-hydrogen-tiered', 'Custom Hydrogen Tiered', '2', '10', '0.1', '0')",
        [],
    )?;
    assert_eq!(
        conn.statistics_model("gemini-4-hydrogen-tiered")?,
        "gemini-4-hydrogen-tiered"
    );
    assert_eq!(
        conn.statistics_model("gemini-4-hydrogen-tiered-high")?,
        "gemini-4-hydrogen-tiered"
    );
    Ok(())
}

#[test]
fn dotted_claude_pricing_rows_answer_to_dashed_models_without_overriding_matches(
) -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    // #10433: models.dev aggregators import Claude rows with a dotted version.
    conn.execute(
        "DELETE FROM model_pricing WHERE model_id = 'claude-mythos-5-2'",
        [],
    )?;
    conn.execute(
        "INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million)
         VALUES ('claude-mythos-5.2', 'kilo', '1', '2'),
                ('claude-dual-5.2', 'dotted', '3', '4'),
                ('claude-dual-5-2', 'dashed', '5', '6'),
                ('claude-pref-5.2', 'dotted', '7', '8'),
                ('claude-pref-5-2-fast', 'prefix', '9', '10'),
                ('claude-pref-5-2-high', 'same as dotted', '7', '8'),
                ('Claude-Case-5.2', 'dotted', '11', '12'),
                ('claude-case-5.2', 'later dup', '13', '14'),
                ('gpt-novel-9.1', 'dotted', '15', '16'),
                ('claude-gpt-9.1', 'desktop', '17', '18')",
        [],
    )?;
    let catalog = PricingCatalog::load(&conn)?;
    let input_price = |model: &str| -> Result<Option<String>, AppError> {
        let sql = conn.find_model_pricing_row(model)?;
        assert_eq!(catalog.find_model_pricing_row(model)?, sql, "{model}");
        Ok(sql.map(|row| row.0))
    };

    for (model, expected) in [
        ("claude-mythos-5-2", Some("1")),
        ("CLAUDE-MYTHOS-5-2", Some("1")),
        ("claude-mythos-5-2-20261201", Some("1")),
        ("anthropic/claude-mythos-5-2", Some("1")),
        ("claude-mythos-5.2", Some("1")),
        // A dashed row still wins over its dotted twin.
        ("claude-dual-5-2", Some("5")),
        // So does an existing prefix match.
        ("claude-pref-5-2", Some("9")),
        // Case variants keep the first row by rowid.
        ("claude-case-5-2", Some("11")),
        // Dots stay significant outside Anthropic's own models.
        ("gpt-novel-9-1", None),
        ("claude-gpt-9-1", None),
    ] {
        assert_eq!(input_price(model)?.as_deref(), expected, "{model}");
    }
    // The base is billed through its prefix row, so its dotted twin's price must not
    // merge an effort tier into it.
    assert_eq!(
        conn.statistics_model("claude-pref-5-2-high")?,
        "claude-pref-5-2-high"
    );
    Ok(())
}

#[test]
fn pricing_snapshot_matches_sql_and_refreshes_after_mutations() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);
    conn.execute("INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million) VALUES ('gpt-under_score-a', 'test', '1', '2'), ('gpt-underXscore-b', 'test', '3', '4'), ('gpt-50%-a', 'test', '5', '6'), ('gpt-500-a', 'test', '7', '8')", [])?;
    // Preserve the original rowid tie break when a user has case variants.
    conn.execute("INSERT INTO model_pricing (model_id, display_name, input_cost_per_million, output_cost_per_million) VALUES ('gpt-CASE-a', 'test', '11', '12'), ('GPT-case-A', 'test', '13', '14')", [])?;
    let catalog = PricingCatalog::load(&conn)?;
    assert_eq!(catalog.exact("gpt-case-a")?.unwrap().0, "11");
    assert_eq!(conn.exact("gpt-case-a")?.unwrap().0, "11");
    let models = {
        let mut stmt = conn.prepare("SELECT model_id FROM model_pricing")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for model in models {
        for candidate in [
            model.clone(),
            model.to_ascii_uppercase(),
            format!("{model}-high"),
            format!("models/{model}"),
        ] {
            assert_eq!(
                catalog.find_model_pricing_row(&candidate)?,
                conn.find_model_pricing_row(&candidate)?,
                "{candidate}"
            );
        }
    }
    for (base, expected) in [("gpt-under_score", "1"), ("gpt-50%", "5")] {
        let row = conn.prefix(base)?.unwrap();
        assert_eq!(row.0, expected);
        assert_eq!(catalog.prefix(base)?, Some(row));
    }
    conn.execute(
        "UPDATE model_pricing SET input_cost_per_million='9' WHERE model_id='gpt-under_score-a'",
        [],
    )?;
    assert_eq!(catalog.exact("GPT-UNDER_SCORE-A")?.unwrap().0, "1");
    assert_eq!(
        PricingCatalog::load(&conn)?
            .exact("GPT-UNDER_SCORE-A")?
            .unwrap()
            .0,
        "9"
    );
    conn.execute_batch("BEGIN; DELETE FROM model_pricing; ROLLBACK;")?;
    assert_eq!(
        PricingCatalog::load(&conn)?
            .exact("GPT-UNDER_SCORE-A")?
            .unwrap()
            .0,
        "9"
    );
    Ok(())
}

#[test]
fn preset_gateway_model_ids_resolve_to_seeded_pricing() -> Result<(), AppError> {
    let db = Database::memory()?;
    let conn = lock_conn!(db.conn);

    for (preset_id, base) in [
        ("deepseek-v4.1-flash-1017", "deepseek-v4.1-flash"),
        ("deepseek/deepseek-v4.1-flash-1017", "deepseek-v4.1-flash"),
        (
            "deepseek-ai/DeepSeek-V4.1-Flash-1017[1m]",
            "deepseek-v4.1-flash",
        ),
        ("deepseek/deepseek-v4.1-flash-1214", "deepseek-v4.1-flash"),
        (
            "accounts/fireworks/models/deepseek-v4p1-flash-1214",
            "deepseek-v4.1-flash",
        ),
        ("mistral-large-4[1m]", "mistral-large-4"),
        ("MiniMax-M4-Highspeed", "minimax-m4-highspeed"),
        ("accounts/fireworks/models/glm-5p3", "glm-5.3"),
        ("accounts/fireworks/models/glm-5p3[1m]", "glm-5.3"),
        ("accounts/fireworks/models/glm-5p3-flash", "glm-5.3-flash"),
        (
            "accounts/fireworks/models/deepseek-v4p1-flash",
            "deepseek-v4.1-flash",
        ),
        ("minimax/m3.1-flash", "minimax-m3.1-flash"),
    ] {
        let expected = conn.find_model_pricing_row(base)?;
        assert!(expected.is_some(), "{base} should be seeded");
        assert_eq!(
            conn.find_model_pricing_row(preset_id)?,
            expected,
            "{preset_id} should price like {base}"
        );
    }

    // The vendor rejoin only applies to shortened names and stays exact-only.
    assert_eq!(
        rejoin_vendor_shorthand("minimax/minimax-m3"),
        None,
        "names that already carry the vendor are left alone"
    );
    assert_eq!(rejoin_vendor_shorthand("openai/m3.1-flash"), None);
    // The dotted fallback is exact-only: a missing base row must not borrow a
    // longer sibling's price (`gemini-3.1-flash` -> `gemini-3.1-flash-lite`).
    conn.execute(
        "INSERT INTO model_pricing (
            model_id, display_name, input_cost_per_million, output_cost_per_million,
            cache_read_cost_per_million, cache_creation_cost_per_million
        ) VALUES ('zz-9.1-flash-lite', 'ZZ', '1', '2', '0', '0')",
        [],
    )?;
    assert_eq!(
        conn.find_model_pricing_row("accounts/fireworks/models/zz-9p1-flash")?,
        None
    );
    // Only a `p` between two digits is a Fireworks version dot.
    assert_eq!(fireworks_version_dots("gpt-4o-mini"), None);
    assert_eq!(
        fireworks_version_dots("llama-v3p1-405b").as_deref(),
        Some("llama-v3.1-405b")
    );
    Ok(())
}
