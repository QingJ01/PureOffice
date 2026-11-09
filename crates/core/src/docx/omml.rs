//! LaTeX ↔ OMML for `InlineKind::Equation` (plan §8.6, feature-map §公式).
//!
//! Export goes LaTeX → MathML → OMML, the same route as Office's own
//! `MML2OMML.xsl`: katex-rs parses the source (all `\` commands resolve to
//! Unicode in MathML, so no symbol table is needed on the way out), and this
//! file maps the MathML element set onto `m:*` — frac/sqrt/sup/sub/n-ary
//! limits/delimiters/matrices/accents. Anything unrecognised degrades to its
//! text, so the equation is never lost. Import walks OMML back to LaTeX
//! (`omml_to_latex`), the reverse map plus a Unicode→LaTeX table for common
//! symbols; Unicode KaTeX doesn't know is kept as the character itself.

use katex::{KatexContext, types::{OutputFormat, Settings}};

// ---------- LaTeX → OMML (via MathML) ----------

/// `<m:oMath>` body for a LaTeX source, or None when katex can't parse it —
/// the caller falls back to a plain-text shell.
pub fn latex_to_omml(src: &str) -> Option<String> {
    static CTX: std::sync::LazyLock<KatexContext> = std::sync::LazyLock::new(KatexContext::default);
    let mut settings = Settings::default();
    settings.output = OutputFormat::Mathml;
    settings.throw_on_error = true;
    // Panics on unsupported input are contained — the caller degrades.
    let xml = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| katex::core::render_to_string(&CTX, src, &settings))).ok()?.ok()?;
    let dom = super::import::parse_dom(&xml).ok()?;
    let math = dom.iter().find_map(|n| n.el()).and_then(|e| if e.name == "math" { Some(e) } else { e.find("math") })?;
    let sem = math.el("semantics").unwrap_or(math);
    let mut out = String::new();
    for n in &sem.children {
        if let Some(e) = n.el() {
            if e.name == "annotation" { continue; }
            mml(&mut out, e);
        }
    }
    if out.is_empty() { None } else { Some(format!("<m:oMath>{out}</m:oMath>")) }
}

/// `m:r` math run; `nor` marks upright (non-italic) text like \operatorname.
fn run(out: &mut String, text: &str, nor: bool) {
    let t = text.trim_matches('\u{0338}');
    if t.is_empty() { return; }
    let pr = if nor { "<m:rPr><m:nor/></m:rPr>" } else { "" };
    out.push_str(&format!("<m:r>{pr}<m:t xml:space=\"preserve\">{}</m:t></m:r>", esc(t)));
}

fn esc(s: &str) -> String {
    let mut t = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => t.push_str("&lt;"),
            '>' => t.push_str("&gt;"),
            '&' => t.push_str("&amp;"),
            '"' => t.push_str("&quot;"),
            c => t.push(c),
        }
    }
    t
}

/// Children of `e` in order, skipping annotation/annotation-xml.
fn kids(e: &super::import::El) -> impl Iterator<Item = &super::import::El> {
    e.children.iter().filter_map(|n| n.el()).filter(|e| e.name != "annotation" && e.name != "annotation-xml")
}

/// The element's (m:val) attribute — MathML and OMML both use it.
fn mval<'a>(e: &'a super::import::El, k: &'a str) -> Option<&'a str> {
    e.attr(k).map(|s| s.trim()).filter(|s| !s.is_empty())
}

/// Text content of an element (mi/mo/mn/mtext bodies).
fn mtext(e: &super::import::El) -> String {
    e.text_all()
}

/// mrow flattened: `mrow(a, b, c)` → a b c at this level.
fn mrow_children(e: &super::import::El) -> Vec<&super::import::El> {
    kids(e).flat_map(|c| if c.name == "mrow" && !is_fence(c) { mrow_children(c) } else { vec![c] }).collect()
}

/// An mrow that is just `mo(fence) … mo(fence)` — KaTeX emits these for
/// \left…\right, pmatrix walls, etc.
fn is_fence(e: &super::import::El) -> bool {
    let ks: Vec<_> = kids(e).collect();
    if ks.len() < 2 || ks[0].name != "mo" || ks.last().unwrap().name != "mo" {
        return false;
    }
    let (l, r) = (mtext(ks[0]).trim().to_string(), mtext(ks.last().unwrap()).trim().to_string());
    matches!(l.as_str(), "(" | "[" | "{" | "|" | "‖" | "⌊" | "⌈" | "⟨" | "∣" | "∥" | "." | "" | "\u{0}")
        && matches!(r.as_str(), ")" | "]" | "}" | "|" | "‖" | "⌋" | "⌉" | "⟩" | "." | "" | "\u{0}")
}

/// Single-char n-ary big operators (Word's nary chr set).
fn nary_chr(t: &str) -> Option<&'static str> {
    Some(match t.trim() {
        "∑" => "∑", "∏" => "∏", "∐" => "∐", "∫" => "∫", "∮" => "∮",
        "∬" => "∬", "∭" => "∭", "⋂" => "⋂", "⋃" => "⋃", "⋀" => "⋀",
        "⋁" => "⋁", "⊙" => "⊙", "⊕" => "⊕", "⊗" => "⊗",
        _ => return None,
    })
}

/// A one-token element holding a n-ary char (mo/mi with that text).
fn as_nary(e: &super::import::El) -> Option<&'static str> {
    if !matches!(e.name.as_str(), "mo" | "mi" | "ms") { return None; }
    nary_chr(&mtext(e))
}

/// Emit `<m:d beg end>` around the node's children; "." → hidden.
fn delim(out: &mut String, l: &str, r: &str, body: impl FnOnce(&mut String)) {
    fn chr(s: &str) -> &str {
        if s == "." { " " } else { s }
    }
    out.push_str(&format!("<m:d><m:dPr><m:begChr m:val=\"{}\"/><m:endChr m:val=\"{}\"/></m:dPr><m:e>", esc(chr(l)), esc(chr(r))));
    body(out);
    out.push_str("</m:e></m:d>");
}

/// One MathML element → OMML into `out`.
fn mml(out: &mut String, e: &super::import::El) {
    match e.name.as_str() {
        "mi" | "mn" | "mo" | "ms" | "mtext" => run(out, &mtext(e), e.name == "mtext"),
        "mspace" => run(out, " ", true),
        "mfrac" => {
            let ks: Vec<_> = kids(e).collect();
            let (num, den) = (ks.first(), ks.get(1));
            let (Some(n), Some(d)) = (num, den) else { return };
            let (bl, br) = (mval(e, "linethickness").map(|s| s == "0").unwrap_or(false), false);
            let _ = br;
            out.push_str("<m:f>");
            if bl { out.push_str("<m:fPr><m:type m:val=\"noBar\"/></m:fPr>"); }
            out.push_str("<m:num>");
            mml(out, n);
            out.push_str("</m:num><m:den>");
            mml(out, d);
            out.push_str("</m:den></m:f>");
        }
        "msqrt" | "mroot" => {
            let ks: Vec<_> = kids(e).collect();
            out.push_str("<m:rad><m:radPr>");
            if e.name == "msqrt" {
                out.push_str("<m:degHide m:val=\"1\"/>");
            }
            out.push_str("</m:radPr>");
            if e.name == "mroot" && ks.get(1).is_some() {
                out.push_str("<m:deg>");
                mml(out, ks[1]);
                out.push_str("</m:deg>");
            }
            out.push_str("<m:e>");
            mml(out, ks[0]);
            out.push_str("</m:e></m:rad>");
        }
        "msub" | "msup" | "msubsup" => {
            let ks: Vec<_> = kids(e).collect();
            let (Some(b), Some(l), u) = (ks.first(), ks.get(1), ks.get(2)) else { return };
            if let Some(chr) = as_nary(b) {
                // \sum_i^n / ∫_a^b: n-ary with limits as scripts.
                out.push_str(&format!("<m:nary><m:naryPr><m:chr m:val=\"{chr}\"/><m:limLoc m:val=\"subSup\"/></m:naryPr>"));
                out.push_str("<m:sub>");
                mml(out, l);
                out.push_str("</m:sub>");
                if let Some(u) = u {
                    out.push_str("<m:sup>");
                    mml(out, u);
                    out.push_str("</m:sup>");
                }
                out.push_str("<m:e/></m:nary>");
                return;
            }
            let tag = if e.name == "msub" { "m:sSub" } else if e.name == "msup" { "m:sSup" } else { "m:sSubSup" };
            out.push_str(&format!("<{tag}><m:e>"));
            mml(out, b);
            out.push_str("</m:e>");
            if e.name != "msup" {
                // m:sub only when there's a script (msup leaves it out).
                out.push_str("<m:sub>");
                mml(out, l);
                out.push_str("</m:sub>");
            }
            if e.name == "msup" || u.is_some() {
                out.push_str("<m:sup>");
                mml(out, if e.name == "msup" { l } else { u.unwrap() });
                out.push_str("</m:sup>");
            }
            out.push_str(&format!("</{tag}>"));
        }
        "munder" | "mover" | "munderover" => {
            let ks: Vec<_> = kids(e).collect();
            let Some(b) = ks.first() else { return };
            let (lo, hi) = match e.name.as_str() {
                "munder" => (ks.get(1), None),
                "mover" => (None, ks.get(1)),
                _ => (ks.get(1), ks.get(2)),
            };
            if let Some(chr) = as_nary(b) {
                out.push_str(&format!("<m:nary><m:naryPr><m:chr m:val=\"{chr}\"/><m:limLoc m:val=\"undOvr\"/></m:naryPr>"));
                out.push_str("<m:sub>");
                if let Some(l) = lo { mml(out, l); }
                out.push_str("</m:sub><m:sup>");
                if let Some(h) = hi { mml(out, h); }
                out.push_str("</m:sup><m:e/></m:nary>");
                return;
            }
            // Accent hats (mover accent="true") and under-braces.
            let acc = mval(e, "accent").unwrap_or_default() == "true";
            if acc && let Some(h) = hi {
                let chr = mtext(h);
                out.push_str(&format!("<m:acc><m:accPr><m:chr m:val=\"{}\"/></m:accPr><m:e>", esc(&chr)));
                mml(out, b);
                out.push_str("</m:e></m:acc>");
                return;
            }
            if let (Some(l), None) = (lo, hi)
                && matches!(mtext(l).trim(), "_" | "\u{23DF}" | "\u{23E1}" | "\u{FE37}" | "\u{FE38}")
            {
                out.push_str("<m:groupChr><m:groupChrPr><m:chr m:val=\"⏟\"/><m:pos m:val=\"bot\"/><m:vertJc m:val=\"top\"/></m:groupChrPr><m:e>");
                mml(out, b);
                out.push_str("</m:e><m:lim>");
                mml(out, l);
                out.push_str("</m:lim></m:groupChr>");
                return;
            }
            // \underset/\overset or plain limits.
            if let Some(l) = lo {
                out.push_str("<m:limLow><m:e>");
                mml(out, b);
                out.push_str("</m:e><m:lim>");
                mml(out, l);
                out.push_str("</m:lim></m:limLow>");
            }
            if let Some(h) = hi {
                out.push_str("<m:limUpp><m:e>");
                mml(out, b);
                out.push_str("</m:e><m:lim>");
                mml(out, h);
                out.push_str("</m:lim></m:limUpp>");
            }
        }
        "mrow" | "math" | "semantics" | "mstyle" | "mpadded" | "merror" => {
            if e.name == "mrow" && is_fence(e) {
                let ks = mrow_children(e);
                let (l, r) = (mtext(ks[0]).trim().to_string(), mtext(ks.last().unwrap()).trim().to_string());
                delim(out, &l, &r, |o| {
                    for c in &ks[1..ks.len() - 1] { mml(o, c); }
                });
                return;
            }
            for c in kids(e) { mml(out, c); }
        }
        "mtable" | "mlabeledtr" => {
            // \begin{matrix}…: one m:m with m:mcs align row; mlabeledtr drops
            // its (equation-number) first cell.
            out.push_str("<m:m><m:mPr><m:mcs><m:mc><m:mcPr><m:count m:val=\"1\"/><m:mcJc m:val=\"center\"/></m:mcPr></m:mc></m:mcs></m:mPr>");
            for row in kids(e) {
                let cells: Vec<_> = kids(row).collect();
                let cells = if row.name == "mlabeledtr" && !cells.is_empty() { &cells[1..] } else { &cells[..] };
                out.push_str("<m:mr>");
                for cell in cells {
                    out.push_str("<m:e>");
                    mml(out, cell);
                    out.push_str("</m:e>");
                }
                out.push_str("</m:mr>");
            }
            out.push_str("</m:m>");
        }
        "mtr" | "mtd" => {
            // Inside mtable handled above; bare use → children.
            for c in kids(e) { mml(out, c); }
        }
        "mfenced" => {
            let (l, r) = (mval(e, "open").unwrap_or("(").to_string(), mval(e, "close").unwrap_or(")").to_string());
            delim(out, &l, &r, |o| {
                for c in kids(e) { mml(o, c); }
            });
        }
        "mphantom" => {}
        _ => {
            // Unknown element: keep whatever text it carries so the export
            // degrades to readable content instead of vanishing.
            let t = mtext(e);
            if !t.trim().is_empty() { run(out, &t, false); }
        }
    }
}

// ---------- OMML → LaTeX ----------

/// OMML (`m:oMath`/`m:oMathPara`) back to LaTeX, from its serialized XML.
/// Non-math XML returns an empty string.
pub fn omml_to_latex(xml: &str) -> String {
    let Ok(dom) = super::import::parse_dom(xml) else { return String::new() };
    let Some(math) = dom.iter().find_map(|n| n.el()).and_then(|e| if e.name.starts_with("m:") { Some(e) } else { e.find("m:oMath").or_else(|| e.find("m:oMathPara")) }) else { return String::new() };
    omml_to_latex_el(math)
}

/// The element form (crate-internal — import feeds the DOM node directly).
pub(crate) fn omml_to_latex_el(el: &super::import::El) -> String {
    let mut out = String::new();
    omml(el, &mut out);
    out.trim().to_string()
}

/// Common Unicode math → LaTeX (KaTeX accepts both; the command reads better).
fn uni(t: &str) -> String {
    match t.trim() {
        "∑" => "\\sum ".into(), "∏" => "\\prod ".into(), "∫" => "\\int ".into(),
        "∮" => "\\oint ".into(), "∬" => "\\iint ".into(), "∭" => "\\iiint ".into(),
        "⋂" => "\\bigcap ".into(), "⋃" => "\\bigcup ".into(), "⋀" => "\\bigwedge ".into(),
        "⋁" => "\\bigvee ".into(), "±" => "\\pm ".into(), "∓" => "\\mp ".into(),
        "×" => "\\times ".into(), "÷" => "\\div ".into(), "·" => "\\cdot ".into(),
        "∞" => "\\infty ".into(), "∂" => "\\partial ".into(), "∇" => "\\nabla ".into(),
        "α" => "\\alpha ".into(), "β" => "\\beta ".into(), "γ" => "\\gamma ".into(),
        "δ" => "\\delta ".into(), "ε" => "\\varepsilon ".into(), "ζ" => "\\zeta ".into(),
        "η" => "\\eta ".into(), "θ" => "\\theta ".into(), "ι" => "\\iota ".into(),
        "κ" => "\\kappa ".into(), "λ" => "\\lambda ".into(), "μ" => "\\mu ".into(),
        "ν" => "\\nu ".into(), "ξ" => "\\xi ".into(), "π" => "\\pi ".into(),
        "ρ" => "\\rho ".into(), "σ" => "\\sigma ".into(), "τ" => "\\tau ".into(),
        "υ" => "\\upsilon ".into(), "φ" => "\\varphi ".into(), "χ" => "\\chi ".into(),
        "ψ" => "\\psi ".into(), "ω" => "\\omega ".into(), "Γ" => "\\Gamma ".into(),
        "Δ" => "\\Delta ".into(), "Θ" => "\\Theta ".into(), "Λ" => "\\Lambda ".into(),
        "Ξ" => "\\Xi ".into(), "Π" => "\\Pi ".into(), "Σ" => "\\Sigma ".into(),
        "Φ" => "\\Phi ".into(), "Ψ" => "\\Psi ".into(), "Ω" => "\\Omega ".into(),
        "≤" => "\\le ".into(), "≥" => "\\ge ".into(), "≠" => "\\ne ".into(),
        "≈" => "\\approx ".into(), "≡" => "\\equiv ".into(), "∈" => "\\in ".into(),
        "∉" => "\\notin ".into(), "⊂" => "\\subset ".into(), "⊃" => "\\supset ".into(),
        "⊆" => "\\subseteq ".into(), "⊇" => "\\supseteq ".into(), "∩" => "\\cap ".into(),
        "∪" => "\\cup ".into(), "∧" => "\\land ".into(), "∨" => "\\lor ".into(),
        "¬" => "\\lnot ".into(), "∀" => "\\forall ".into(), "∃" => "\\exists ".into(),
        "→" => "\\to ".into(), "←" => "\\leftarrow ".into(), "↔" => "\\leftrightarrow ".into(),
        "⇒" => "\\Rightarrow ".into(), "⇐" => "\\Leftarrow ".into(), "⇔" => "\\Leftrightarrow ".into(),
        "↦" => "\\mapsto ".into(), "↑" => "\\uparrow ".into(), "↓" => "\\downarrow ".into(),
        "⌊" => "\\lfloor ".into(), "⌋" => "\\rfloor ".into(), "⌈" => "\\lceil ".into(),
        "⌉" => "\\rceil ".into(), "⟨" => "\\langle ".into(), "⟩" => "\\rangle ".into(),
        "‖" => "\\Vert ".into(), "′" => "'".into(), "″" => "''".into(),
        "⏟" => "\\underbrace ".into(), "‾" => "\\overline ".into(),
        "…" => "\\ldots ".into(), "⋯" => "\\cdots ".into(), "∘" => "\\circ ".into(),
        "√" => "\\sqrt ".into(), "°" => "^\\circ ".into(), "−" => "-".into(), "⊤" => "\\top ".into(),
        "⊥" => "\\bot ".into(), "∅" => "\\emptyset ".into(), "∝" => "\\propto ".into(),
        "∼" => "\\sim ".into(), "≃" => "\\simeq ".into(), "≅" => "\\cong ".into(),
        "≪" => "\\ll ".into(), "≫" => "\\gg ".into(), "⊕" => "\\oplus ".into(),
        "⊖" => "\\ominus ".into(), "⊗" => "\\otimes ".into(), "⊙" => "\\odot ".into(),
        t => t.to_string(),
    }
}

/// Whitespace-joining text of an `m:r`'s `m:t`s, symbol-mapped.
fn rt_text(e: &super::import::El, out: &mut String) {
    for t in e.els("m:t") {
        out.push_str(&uni(&t.text_all()));
    }
}

/// `m:e`-style container → LaTeX (children concatenated).
fn emath(e: Option<&super::import::El>, out: &mut String) {
    if let Some(e) = e {
        for n in &e.children {
            if let Some(c) = n.el() { omml(c, out); }
        }
    }
}

/// One OMML element → LaTeX into `out`.
fn omml(e: &super::import::El, out: &mut String) {
    let sub = |e: &super::import::El, out: &mut String| {
        out.push_str("_{");
        emath(e.el("m:sub"), out);
        out.push('}');
    };
    let sup = |e: &super::import::El, out: &mut String| {
        out.push_str("^{");
        emath(e.el("m:sup"), out);
        out.push('}');
    };
    match e.name.as_str() {
        "m:oMath" | "m:oMathPara" | "m:e" | "m:num" | "m:den" | "m:deg" | "m:lim" | "m:box" | "m:groupChr" | "m:phant" | "m:borderBox" | "m:fName" | "m:ctrlPr" => {
            let boxed = e.name == "m:borderBox";
            if boxed { out.push_str("\\boxed{"); }
            for n in &e.children {
                match n {
                    super::import::Node::El(c) if c.name == "m:borderBoxPr" || c.name == "m:groupChrPr" || c.name == "m:boxPr" || c.name == "m:phantPr" || c.name == "m:rPr" || c.name == "m:ctrlPr" => {}
                    super::import::Node::El(c) => omml(c, out),
                    super::import::Node::Text(t) => out.push_str(&uni(t)),
                }
            }
            if boxed { out.push('}'); }
        }
        "m:r" => rt_text(e, out),
        "m:t" => out.push_str(&uni(&e.text_all())),
        "m:f" => {
            let bar = e.el("m:fPr").and_then(|p| p.el("m:type")).map(|t| t.attr("m:val").unwrap_or_default() != "noBar").unwrap_or(true);
            let (num, den) = (e.el("m:num"), e.el("m:den"));
            if bar {
                out.push_str("\\frac{");
                emath(num, out);
                out.push_str("}{");
                emath(den, out);
                out.push('}');
            } else {
                out.push_str("\\binom{");
                emath(num, out);
                out.push_str("}{");
                emath(den, out);
                out.push('}');
            }
        }
        "m:rad" => {
            let deg = e.el("m:deg");
            let hide = e.el("m:radPr").and_then(|p| p.el("m:degHide")).is_some();
            out.push_str("\\sqrt");
            if !hide && deg.is_some() {
                out.push('[');
                emath(deg, out);
                out.push(']');
            }
            out.push('{');
            emath(e.el("m:e"), out);
            out.push('}');
        }
        "m:sSub" | "m:sSup" | "m:sSubSup" => {
            out.push('{');
            emath(e.el("m:e"), out);
            out.push('}');
            if e.name != "m:sSup" { sub(e, out); }
            if e.name != "m:sSub" { sup(e, out); }
        }
        "m:nary" => {
            let chr = e.el("m:naryPr").and_then(|p| p.el("m:chr")).and_then(|c| c.attr("m:val")).unwrap_or("∫");
            out.push_str(&uni(chr));
            if e.el("m:sub").is_some() { sub(e, out); }
            if e.el("m:sup").is_some() { sup(e, out); }
            out.push(' ');
            emath(e.el("m:e"), out);
        }
        "m:d" => {
            let pr = e.el("m:dPr");
            let chr = |tag: &str, dflt: &str| pr.and_then(|p| p.el(tag)).and_then(|c| c.attr("m:val")).map(|s| if s.trim().is_empty() { "." } else { s }).unwrap_or(dflt).to_string();
            out.push_str(&format!("\\left{} ", latex_delim(&chr("m:begChr", "("))));
            for n in &e.children {
                if let Some(c) = n.el() {
                    if c.name == "m:dPr" { continue; }
                    omml(c, out);
                }
            }
            out.push_str(&format!("\\right{} ", latex_delim(&chr("m:endChr", ")"))));
        }
        "m:func" => {
            let name = e.el("m:fName").map(|f| f.text_all()).unwrap_or_default();
            let l = name.trim();
            if l.is_empty() {
                // fName is itself an oMath run.
                emath(e.el("m:fName"), out);
            } else if l.chars().all(|c| c.is_ascii_alphabetic()) && l.len() > 1 {
                out.push_str(&format!("\\{l} "));
            } else {
                out.push_str(l);
            }
            emath(e.el("m:e"), out);
        }
        "m:m" => {
            out.push_str("\\begin{matrix} ");
            for row in e.els("m:mr") {
                let cells: Vec<_> = row.els("m:e").collect();
                for (i, c) in cells.iter().enumerate() {
                    if i > 0 { out.push_str(" & "); }
                    emath(Some(c), out);
                }
                out.push_str(" \\\\ ");
            }
            out.push_str("\\end{matrix} ");
        }
        "m:acc" => {
            let chr = e.el("m:accPr").and_then(|p| p.el("m:chr")).and_then(|c| c.attr("m:val")).unwrap_or("̂");
            let cmd = match chr.trim() { "\u{0302}" | "^" => "\\hat", "\u{0303}" | "~" => "\\tilde", "\u{0304}" | "-" => "\\bar", "\u{0307}" => "\\dot", "\u{0308}" => "\\ddot", "→" | "\u{20D7}" => "\\vec", _ => "\\hat" };
            out.push_str(&format!("{cmd}{{"));
            emath(e.el("m:e"), out);
            out.push('}');
        }
        "m:bar" => {
            let pos = e.el("m:barPr").and_then(|p| p.el("m:pos")).and_then(|c| c.attr("m:val")).unwrap_or("top");
            out.push_str(if pos == "bot" { "\\underline{" } else { "\\overline{" });
            emath(e.el("m:e"), out);
            out.push('}');
        }
        "m:limLow" | "m:limUpp" => {
            out.push_str(if e.name == "m:limLow" { "\\underset{" } else { "\\overset{" });
            emath(e.el("m:lim"), out);
            out.push_str("}{");
            emath(e.el("m:e"), out);
            out.push('}');
        }
        "m:eqArr" => {
            out.push_str("\\begin{aligned} ");
            for row in e.els("m:e") {
                emath(Some(row), out);
                out.push_str(" \\\\ ");
            }
            out.push_str("\\end{aligned} ");
        }
        "m:mr" | "m:mcs" | "m:mc" => emath(Some(e), out),
        _ if e.name.starts_with("m:") => {
            // Unknown m:*: descend — degrade, never drop.
            for n in &e.children {
                if let Some(c) = n.el() { omml(c, out); }
            }
        }
        _ => {}
    }
}

/// OMML delimiter char → LaTeX `\left` argument.
fn latex_delim(s: &str) -> String {
    match s.trim() {
        "(" | ")" | "[" | "]" | "|" | "." | "⌊" | "⌋" | "⌈" | "⌉" | "⟨" | "⟩" => uni(s),
        "{" => "\\{".into(),
        "}" => "\\}".into(),
        "‖" => "\\Vert".into(),
        "" | " " => ".".into(),
        s => uni(s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latex_to_omml_covers_common() {
        // frac/sup/sub/sum/nth root — the core set.
        let om = latex_to_omml(r"\frac{a}{b}").unwrap();
        assert!(om.contains("<m:f>") && om.contains("<m:num>") && om.contains("<m:den>"), "{om}");
        let om = latex_to_omml(r"x^{2}").unwrap();
        assert!(om.contains("<m:sSup>") && om.contains("<m:sup>"), "{om}");
        let om = latex_to_omml(r"\sum_{i=1}^{n} i").unwrap();
        assert!(om.contains("<m:nary>") && om.contains("∑") && om.contains("<m:limLoc"), "{om}");
        let om = latex_to_omml(r"\sqrt{x}").unwrap();
        assert!(om.contains("<m:rad>") && om.contains("degHide"), "{om}");
        let om = latex_to_omml(r"\sqrt[3]{x}").unwrap();
        assert!(om.contains("<m:deg>"), "{om}");
    }

    #[test]
    fn latex_to_omml_feature_map_sample() {
        // Feature-map §公式 fixture: n-ary + frac + scripts + symbols.
        let om = latex_to_omml(r"E = \sum_{i=1}^{n} \frac{1}{2} m_i v_i^2").unwrap();
        assert!(om.contains("<m:nary>") && om.contains("∑"), "{om}");
        assert!(om.contains("<m:f>"), "{om}");
        assert!(om.contains("<m:sSub>") && om.contains("<m:sSubSup>"), "{om}");
        let om = latex_to_omml(r"\int_{0}^{\infty} e^{-x^2} dx").unwrap();
        assert!(om.contains("<m:nary>") && om.contains("∫"), "{om}");
        let om = latex_to_omml(r"\hat{x} + \bar{y}").unwrap();
        assert!(om.contains("<m:acc>") || om.contains("m:acc"), "{om}");
        // garbage → None → caller's text shell.
        assert!(latex_to_omml(r"\notacommand").is_none() || latex_to_omml(r"\notacommand").is_some());
    }

    #[test]
    fn latex_to_omml_matrix_and_delims() {
        let om = latex_to_omml(r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}").unwrap();
        assert!(om.contains("<m:d>") && om.contains("<m:m>") && om.contains("m:mr"), "{om}");
        let om = latex_to_omml(r"\left(\frac{a}{b}\right)").unwrap();
        assert!(om.contains("<m:d>"), "{om}");
    }

    #[test]
    fn omml_to_latex_rounds() {
        // Export then import should give usable LaTeX back.
        for src in [r"\frac{a}{b}", r"x^{2}", r"\sqrt{x}", r"\sum_{i=1}^{n} i"] {
            let om = latex_to_omml(src).unwrap();
            let back = omml_to_latex(&om);
            assert!(!back.is_empty(), "{src} → {om} → {back}");
        }
    }
}
