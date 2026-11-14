//! Known export losses, not an exhaustive validation of the destination format.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub code: &'static str,
    pub zh: String,
    pub en: String,
    pub blocking: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report { pub issues: Vec<Issue> }

impl Report {
    pub fn add(&mut self, code: &'static str, zh: &'static str, en: &'static str, blocking: bool) {
        if !self.issues.iter().any(|i|i.code==code) { self.issues.push(Issue {code,zh:zh.into(),en:en.into(),blocking}); }
    }
    pub fn add_detail(&mut self, code: &'static str, zh: String, en: String, blocking: bool) {
        if !self.issues.iter().any(|i|i.code==code&&i.zh==zh&&i.en==en&&i.blocking==blocking) {self.issues.push(Issue {code,zh,en,blocking});}
    }
    pub fn blocked(&self) -> bool { self.issues.iter().any(|i|i.blocking) }
    pub fn is_empty(&self) -> bool { self.issues.is_empty() }
    pub fn has(&self, code: &str) -> bool { self.issues.iter().any(|i|i.code==code) }
    pub fn error(&self) -> Option<String> {
        self.blocked().then(||self.issues.iter().filter(|i|i.blocking).map(|i|i.en.as_str()).collect::<Vec<_>>().join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compatibility_report_deduplicates_and_blocks() {
        let mut r=Report::default();
        r.add("layout","版式","Layout",false);r.add("layout","版式","Layout",false);
        assert_eq!(r.issues.len(),1);assert_eq!(r.error(),None);
        r.add("limit","超限","Limit exceeded",true);
        assert_eq!(r.error().as_deref(),Some("Limit exceeded"));
    }

    #[test]
    fn compatibility_details_keep_distinct_ranges_with_the_same_code() {
        let mut r=Report::default();
        for range in ["A1","B2","A1"] {r.add_detail("rules",format!("区域 {range}"),format!("Range {range}"),true);}
        assert_eq!(r.issues.len(),2);assert!(r.has("rules"));assert_eq!(r.error().as_deref(),Some("Range A1; Range B2"));
    }
}
