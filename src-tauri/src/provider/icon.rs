//! Provider icons can be legacy names or uploaded PNGs. Library entries must be PNGs.

use std::io::Cursor;

use base64::Engine;

/// 自定义图标的前缀，和前端 `src/utils/customIcon.ts` 的 `CUSTOM_ICON_PREFIX` 一致。
pub(crate) const CUSTOM_ICON_PREFIX: &str = "data:image/png;base64,";

/// 整个 data URI 的长度上限，和前端的 `MAX_CUSTOM_ICON_LENGTH` 一致。
/// 前端输出 96×96 的 PNG，最坏情况（不可压缩）base64 后约 50 KB。
pub(crate) const MAX_CUSTOM_ICON_LENGTH: usize = 64 * 1024;

/// PNG 宽高上限。前端只输出 `OUTPUT_SIZE`（96×96），留出余量即可。
pub(crate) const MAX_CUSTOM_ICON_DIMENSION: u32 = 256;

/// 解码时允许分配的内存：256×256 的 16 位 RGBA 是 512 KiB，留一倍余量
const DECODE_LIMIT_BYTES: usize = 1024 * 1024;

/// 任何以 `data:` 开头的值都按自定义图标处理，包括损坏的图片。
pub(crate) fn is_custom_icon(icon: &str) -> bool {
    icon.starts_with("data:")
}

/// Keep arbitrary legacy names editable. Only data URIs need a PNG check.
pub(crate) fn is_valid_provider_icon(icon: Option<&str>) -> bool {
    icon.is_none_or(|icon| !is_custom_icon(icon) || is_valid_custom_icon(icon))
}

/// 完整解码一遍：签名、块校验和、像素数据都要完好，宽高在上限内，解码内存有上限。
pub(crate) fn is_valid_custom_icon(icon: &str) -> bool {
    if icon.len() > MAX_CUSTOM_ICON_LENGTH {
        return false;
    }
    let Some(encoded) = icon.strip_prefix(CUSTOM_ICON_PREFIX) else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    let decoder = png::Decoder::new_with_limits(
        Cursor::new(bytes.as_slice()),
        png::Limits {
            bytes: DECODE_LIMIT_BYTES,
        },
    );
    let Ok(mut reader) = decoder.read_info() else {
        return false;
    };
    let (width, height) = reader.info().size();
    // 先看宽高再分配像素缓冲区
    if width == 0
        || height == 0
        || width > MAX_CUSTOM_ICON_DIMENSION
        || height > MAX_CUSTOM_ICON_DIMENSION
    {
        return false;
    }
    let Some(size) = reader.output_buffer_size() else {
        return false;
    };
    let mut buf = vec![0; size];
    reader.next_frame(&mut buf).is_ok() && reader.finish().is_ok()
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    /// 用真正的编码器生成一张 PNG
    pub(crate) fn encode_png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let pixels: Vec<u8> = (0..width * height * 4).map(|i| (i % 251) as u8).collect();
            writer.write_image_data(&pixels).unwrap();
        }
        out
    }

    pub(crate) fn data_uri(bytes: &[u8]) -> String {
        format!(
            "{CUSTOM_ICON_PREFIX}{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }
}
