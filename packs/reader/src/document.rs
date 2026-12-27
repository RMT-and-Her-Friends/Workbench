use dom_query::NodeRef;
use std::collections::HashMap;
use url::Url;

const MAX_TEXT: usize = 64 * 1024;
const MAX_LINKS: usize = 128;

#[derive(Debug)]
pub struct Document {
    pub title: String,
    pub text: String,
    pub links: Vec<Link>,
    pub truncated: bool,
}

#[derive(Debug, serde::Serialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

fn short(value: &str, limit: usize) -> String {
    let mut text = Text::default();
    text.append(value, limit);
    text.value
}

fn hidden(node: NodeRef<'_>) -> bool {
    node.has_attr("hidden")
        || node
            .attr("aria-hidden")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || node.attr("style").is_some_and(|style| {
            style.split(';').any(|rule| {
                let Some((key, value)) = rule.split_once(':') else {
                    return false;
                };
                let value = value.split('!').next().unwrap_or_default().trim();
                (key.trim().eq_ignore_ascii_case("display") && value.eq_ignore_ascii_case("none"))
                    || (key.trim().eq_ignore_ascii_case("visibility")
                        && value.eq_ignore_ascii_case("hidden"))
            })
        })
}

#[derive(Default)]
struct Text {
    value: String,
    len: usize,
    pending: Option<char>,
    truncated: bool,
}

impl Text {
    fn push(&mut self, text: &str) {
        self.append(text, MAX_TEXT);
    }

    fn append(&mut self, text: &str, limit: usize) {
        for ch in text.chars() {
            if ch.is_whitespace() {
                self.pending.get_or_insert(' ');
                continue;
            }
            let separator = self.pending.take().filter(|_| self.len > 0);
            let needed = 1 + usize::from(separator.is_some());
            if self.len + needed > limit {
                self.truncated = true;
                break;
            }
            if let Some(c) = separator {
                self.value.push(c);
            }
            self.value.push(ch);
            self.len += needed;
        }
    }
}

pub fn parse_html(base: &Url, html: &str) -> Document {
    let dom = dom_query::Document::from(html);
    let mut title = String::new();
    let mut page_base = None;
    if let Some(head) = dom.head() {
        for node in head.children_it(false) {
            match node.node_name().as_deref() {
                Some("title") if title.is_empty() && !hidden(node) => {
                    title = short(&node.text(), 256)
                }
                Some("base") if page_base.is_none() => {
                    page_base = node
                        .attr("href")
                        .and_then(|href| base.join(&href).ok())
                        .filter(|url| url.as_str().len() <= 4096);
                }
                _ => {}
            }
        }
    }
    let base = page_base.as_ref().unwrap_or(base);
    let mut text = Text::default();
    let mut links = Vec::new();
    let mut numbers = HashMap::new();
    let mut links_truncated = false;

    // Track closing tags explicitly so even deeply nested pages use no recursion.
    enum Step<'a> {
        Visit(NodeRef<'a>),
        Line,
        EndLink(NodeRef<'a>, usize),
    }
    let mut stack = Vec::new();
    if let Some(body) = dom.body()
        && !body.parent().is_some_and(hidden)
    {
        stack.push(Step::Visit(body));
    }
    while let Some(step) = stack.pop() {
        if text.truncated {
            break;
        }
        match step {
            Step::Line => text.pending = Some('\n'),
            Step::EndLink(node, start) => {
                let Some(href) = node.attr("href") else {
                    continue;
                };
                let href = href.trim();
                if href.is_empty() || href.starts_with('#') {
                    continue;
                }
                let Some(url) = base
                    .join(href)
                    .ok()
                    .and_then(|u| crate::web_url(u.as_str()).ok())
                else {
                    continue;
                };
                let number = if let Some(&n) = numbers.get(url.as_str()) {
                    n
                } else {
                    if links.len() == MAX_LINKS {
                        links_truncated = true;
                        continue;
                    }
                    let mut label = short(&text.value[start..], 120);
                    if label.is_empty() {
                        label = short(
                            &node
                                .attr("aria-label")
                                .or_else(|| node.attr("title"))
                                .unwrap_or_default(),
                            120,
                        );
                    }
                    links.push(Link {
                        label,
                        url: url.to_string(),
                    });
                    numbers.insert(String::from(url), links.len());
                    links.len()
                };
                let marker = format!("[{number}]");
                if text.len + marker.len() + usize::from(text.pending.is_some()) > MAX_TEXT {
                    text.truncated = true;
                } else {
                    text.push(&marker);
                }
            }
            Step::Visit(node) => {
                if let Some(next) = node.next_sibling() {
                    stack.push(Step::Visit(next));
                }
                if node.is_text() {
                    text.push(&node.text());
                    continue;
                }
                let Some(tag) = node.node_name() else {
                    continue;
                };
                if hidden(node) {
                    continue;
                }
                match &*tag {
                    "script" | "style" | "template" | "svg" | "noscript" | "iframe" | "canvas"
                    | "object" | "form" | "input" | "textarea" | "select" | "button"
                    | "datalist" | "nav" | "aside" | "footer" => continue,
                    "article" | "section" | "main" | "header" | "div" | "p" | "blockquote"
                    | "pre" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "dt" | "dd"
                    | "tr" | "figure" | "figcaption" | "br" | "hr" => {
                        text.pending = Some('\n');
                        stack.push(Step::Line);
                    }
                    "td" | "th" => {
                        text.pending.get_or_insert(' ');
                    }
                    "a" => stack.push(Step::EndLink(node, text.value.len())),
                    "img" => {
                        if let Some(alt) = node.attr("alt") {
                            text.push(&alt);
                        }
                    }
                    _ => {}
                }
                if let Some(child) = node.first_child() {
                    stack.push(Step::Visit(child));
                }
            }
        }
    }
    Document {
        title,
        text: text.value,
        links,
        truncated: text.truncated || links_truncated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(html: &str) -> Document {
        parse_html(&Url::parse("https://example.org/posts/1").unwrap(), html)
    }

    #[test]
    fn visible_content_and_block_boundaries() {
        let doc = parse(
            r#"<title> A &amp; B </title><nav>menu</nav><h1>标题</h1>
            <script>js</script><style>css</style><template>tmp</template><svg>icon</svg>
            <div hidden><a href="/secret">secret</a></div><b aria-hidden="true">x</b>
            <i style="DISPLAY: none !important">x</i><form>login</form>
            <p>你<b>好</b>  world<br>next</p><footer>noise</footer>"#,
        );
        assert_eq!(doc.title, "A & B");
        assert_eq!(doc.text, "标题\n你好 world\nnext");
        assert!(doc.links.is_empty());
        assert!(!doc.truncated);
    }

    #[test]
    fn numbers_only_safe_links_and_reuses_absolute_urls() {
        let doc = parse(
            r#"<base href="../docs/"><a href="a">Read <b>me</b><i hidden>x</i></a>
            <a href="/docs/a">again</a> <a href="//example.org/b"><img alt="B"></a>
            <a href="javascript:noop()">js</a> <a href="file:///a">file</a>
            <a href="https://user:pass@example.org/">credentials</a>"#,
        );
        assert_eq!(doc.text, "Read me[1] again[1] B[2] js file credentials");
        assert_eq!(doc.links.len(), 2);
        assert_eq!(doc.links[0].label, "Read me");
        assert_eq!(doc.links[0].url, "https://example.org/docs/a");
        assert_eq!(doc.links[1].url, "https://example.org/b");
    }

    #[test]
    fn bounds_unicode_and_link_count() {
        let mut html = format!(
            "<title>{}</title><a href='/first'>{}</a>",
            "题".repeat(300),
            "文".repeat(150)
        );
        for i in 1..=MAX_LINKS {
            html.push_str(&format!("<a href='/{i}'>x</a>"));
        }
        let doc = parse(&html);
        assert!(doc.truncated);
        assert_eq!(doc.title.chars().count(), 256);
        assert_eq!(doc.links.len(), MAX_LINKS);
        assert_eq!(doc.links[0].label.chars().count(), 120);
        assert!(!doc.text.contains("[129]"));
        let doc = parse(&"文".repeat(MAX_TEXT + 1));
        assert!(doc.truncated);
        assert_eq!(doc.text.chars().count(), MAX_TEXT);
    }

    #[test]
    fn deep_nesting_emits_each_text_node_once() {
        let doc = parse(&format!(
            "{}deep{}",
            "<div>".repeat(1024),
            "</div>".repeat(1024)
        ));
        assert_eq!(doc.text, "deep");
    }
}
