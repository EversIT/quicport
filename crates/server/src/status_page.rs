//! Cloudflare-style status page for the customer-facing proxy path (unknown
//! host / tunnel-client not connected / origin didn't respond) - ported
//! verbatim (copy, styling, and the "You -> Eversit Tunnel -> origin"
//! step diagram) from the old TS `renderStatusPage`/`sendStatusPage` in
//! `apps/tunnel-server/src/main.ts`. Makes clear to the *visitor* which hop
//! actually failed, since from their side a plain 502/504 reads as "the
//! whole site is down" when it's usually just the machine behind the
//! tunnel, not Eversit's own infrastructure. `steps` mirrors that diagram;
//! omit it for failures that aren't really an origin/tunnel-client problem
//! (unknown host - there's no tunnel to diagnose here at all).

use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

pub struct Step {
    pub label: &'static str,
    pub ok: bool,
}

pub struct StatusPageOptions<'a> {
    pub status: StatusCode,
    pub title: &'a str,
    pub description: &'a str,
    pub request_id: String,
    pub steps: Option<Vec<Step>>,
    pub detail: Option<&'a str>,
}

fn escape_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_steps(steps: &[Step]) -> String {
    let mut html = String::from("<div class=\"steps\">");
    for (i, step) in steps.iter().enumerate() {
        if i > 0 {
            let line_ok = steps[i - 1].ok && step.ok;
            html.push_str(&format!(
                "<div class=\"line{}\"></div>",
                if line_ok { " ok" } else { "" }
            ));
        }
        html.push_str(&format!(
            r#"<div class="step {}"><div class="dot">{}</div><div class="label">{}</div></div>"#,
            if step.ok { "ok" } else { "bad" },
            if step.ok { "&#10003;" } else { "&#10005;" },
            escape_html(step.label),
        ));
    }
    html.push_str("</div>");
    html
}

fn render_status_page(opts: &StatusPageOptions) -> String {
    let steps_html = opts
        .steps
        .as_ref()
        .map(|steps| render_steps(steps))
        .unwrap_or_default();
    let detail_html = opts
        .detail
        .map(|detail| format!(r#"<div class="detail">{}</div>"#, escape_html(detail)))
        .unwrap_or_default();

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title} - Eversit Tunnel</title>
<style>
  :root {{
    color-scheme: light dark;
    --accent: oklch(62.04% .195 253.83);
    --bg: #ffffff;
    --fg: #0a0a0a;
    --muted: #6b7280;
    --border: #e5e7eb;
    --ok: #16a34a;
    --bad: #dc2626;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{ --bg: #0a0a0a; --fg: #fafafa; --muted: #9ca3af; --border: #27272a; }}
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px;
    background: var(--bg);
    color: var(--fg);
    font-family: ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  }}
  .wrap {{ max-width: 560px; width: 100%; text-align: center; }}
  .brand {{
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-weight: 700;
    font-size: 13px;
    letter-spacing: .08em;
    color: var(--accent);
    margin-bottom: 40px;
    text-transform: uppercase;
  }}
  .eyebrow {{
    font-size: 13px;
    font-weight: 600;
    letter-spacing: .05em;
    text-transform: uppercase;
    color: var(--muted);
    margin-bottom: 8px;
  }}
  h1 {{ font-size: 26px; font-weight: 700; margin: 0 0 12px; line-height: 1.3; }}
  p.desc {{ color: var(--muted); font-size: 15px; line-height: 1.6; margin: 0 0 36px; }}
  .steps {{ display: flex; align-items: flex-start; justify-content: center; margin-bottom: 32px; }}
  .step {{ display: flex; flex-direction: column; align-items: center; gap: 8px; width: 96px; }}
  .step .dot {{
    width: 36px; height: 36px; border-radius: 9999px;
    display: flex; align-items: center; justify-content: center;
    border: 2px solid var(--border);
    font-size: 15px;
  }}
  .step.ok .dot {{ border-color: var(--ok); color: var(--ok); }}
  .step.bad .dot {{
    border-color: var(--bad);
    color: var(--bad);
    background: color-mix(in oklab, var(--bad) 12%, transparent);
  }}
  .step .label {{ font-size: 12px; color: var(--muted); font-weight: 500; }}
  .line {{ flex: 1 1 auto; height: 2px; background: var(--border); margin-top: 17px; }}
  .line.ok {{ background: var(--ok); }}
  .detail {{
    text-align: left;
    background: color-mix(in oklab, var(--fg) 4%, transparent);
    border: 1px solid var(--border);
    border-radius: 16px;
    padding: 14px 18px;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 13px;
    color: var(--muted);
    word-break: break-word;
    margin-bottom: 32px;
  }}
  footer {{ font-size: 12px; color: var(--muted); }}
  footer a {{ color: var(--accent); text-decoration: none; }}
</style>
</head>
<body>
  <div class="wrap">
    <div class="brand">Eversit Tunnel</div>
    <div class="eyebrow">Error {status}</div>
    <h1>{title}</h1>
    <p class="desc">{description}</p>
    {steps_html}
    {detail_html}
    <footer>Request ID: {request_id} &middot; <a href="https://eversit.de">eversit.de</a></footer>
  </div>
</body>
</html>"#,
        status = opts.status.as_u16(),
        title = escape_html(opts.title),
        description = escape_html(opts.description),
        request_id = escape_html(&opts.request_id),
    )
}

pub fn send_status_page(opts: StatusPageOptions) -> Response {
    let status = opts.status;
    let body = render_status_page(&opts);
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        axum::http::header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    response.headers_mut().insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_in_title_description_and_detail() {
        let opts = StatusPageOptions {
            status: StatusCode::BAD_GATEWAY,
            title: "<script>",
            description: "a & b",
            request_id: "abc".to_string(),
            steps: None,
            detail: Some("<b>bold</b>"),
        };
        let html = render_status_page(&opts);
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("a &amp; b"));
        assert!(html.contains("&lt;b&gt;bold&lt;/b&gt;"));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn renders_steps_with_ok_and_bad_markers() {
        let opts = StatusPageOptions {
            status: StatusCode::BAD_GATEWAY,
            title: "t",
            description: "d",
            request_id: "abc".to_string(),
            steps: Some(vec![
                Step {
                    label: "You",
                    ok: true,
                },
                Step {
                    label: "Eversit Tunnel",
                    ok: true,
                },
                Step {
                    label: "Tunnel Client",
                    ok: false,
                },
            ]),
            detail: None,
        };
        let html = render_status_page(&opts);
        assert!(html.contains("step ok"));
        assert!(html.contains("step bad"));
        assert!(html.contains("line ok"));
    }

    #[test]
    fn omits_steps_and_detail_when_absent() {
        let opts = StatusPageOptions {
            status: StatusCode::NOT_FOUND,
            title: "t",
            description: "d",
            request_id: "abc".to_string(),
            steps: None,
            detail: None,
        };
        let html = render_status_page(&opts);
        assert!(!html.contains("class=\"steps\""));
        assert!(!html.contains("class=\"detail\""));
    }
}
