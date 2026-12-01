//! A picture of what a page shows now (`browser_look`): its view, one pixel of the picture to one CSS pixel
//! of the page, whatever device scale it is laid out at, so a place in the picture is a place a click by `x`
//! and `y` takes. The browser keeps nothing of it: it goes to the agent, and under its words when it shows it.

use serde_json::json;

use super::cdp::Cdp;

/// A PNG larger than this, as a page of photographs makes, is sent as a JPEG instead.
const PNG_MOST: usize = 60 * 1024;
const JPEG_QUALITY: u32 = 50;

/// A picture, as the browser gives it: base64, and its kind.
pub struct Picture {
    pub data: String,
    pub mime: &'static str,
}

/// The page's view, `width` by `height` CSS pixels laid out at `ratio` device pixels each, as a PNG, or a
/// JPEG when the PNG is too large.
pub(crate) async fn picture(
    cdp: &Cdp,
    on: Option<&str>,
    (width, height, ratio): (u32, u32, f64),
) -> Result<Picture, String> {
    let metrics = cdp.call("Page.getLayoutMetrics", json!({}), on).await?;
    let view = &metrics["cssVisualViewport"];
    let scroll = |key: &str| view[key].as_f64().unwrap_or_default();
    // The clip is in the document's CSS pixels: the view is where the page is scrolled to. The browser
    // draws it at the device scale times `scale`, so this scale gives one picture pixel a CSS pixel.
    let clip = json!({
        "x": scroll("pageX"), "y": scroll("pageY"), "width": width, "height": height, "scale": 1.0 / ratio,
    });
    let png = shot(cdp, on, json!({ "format": "png", "clip": clip })).await?;
    // Base64 is four characters for three bytes.
    if png.len() / 4 * 3 <= PNG_MOST {
        return Ok(Picture {
            data: png,
            mime: "image/png",
        });
    }
    let jpeg = json!({ "format": "jpeg", "quality": JPEG_QUALITY, "clip": clip });
    Ok(Picture {
        data: shot(cdp, on, jpeg).await?,
        mime: "image/jpeg",
    })
}

async fn shot(cdp: &Cdp, on: Option<&str>, ask: serde_json::Value) -> Result<String, String> {
    let shot = cdp.call("Page.captureScreenshot", ask, on).await?;
    shot["data"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| "The browser gave no picture".into())
}
