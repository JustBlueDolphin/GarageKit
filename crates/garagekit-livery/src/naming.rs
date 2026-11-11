//! Filename and label conventions inferred from the car's own liveries.
use crate::Car;
use garagekit_meta::workspace::Workspace;
pub fn valid_model_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 63
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn split(s: &str) -> (&str, Option<u32>) {
    let n = s.trim_end_matches(|c: char| c.is_ascii_digit());
    (n, s[n.len()..].parse().ok())
}
#[derive(Debug, Clone)]
pub struct Naming {
    pub model_prefix: String,
    pub next_number: u32,
    pub label_prefix: String,
    pub next_label_number: u32,
    pub literal_labels: bool,
}
impl Naming {
    pub fn for_car(ws: &Workspace, car: &Car, template: usize) -> Self {
        let t = &car.liveries[template];
        let (p, n) = split(&t.model_name);
        let prefix = if n.is_some() {
            p.to_string()
        } else {
            format!("{}_", t.model_name)
        };
        let mut next = car
            .liveries
            .iter()
            .filter_map(|l| {
                let (p, n) = split(&l.model_name);
                p.eq_ignore_ascii_case(&prefix).then_some(n).flatten()
            })
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        while ws
            .stream_index
            .contains_key(&format!("{prefix}{next}.yft").to_ascii_lowercase())
        {
            next += 1;
        }
        let label = t.label.as_deref().unwrap_or("");
        let (lp, ln) = split(label);
        let label_prefix = if label.is_empty() {
            prefix.to_ascii_uppercase()
        } else if ln.is_some() {
            lp.into()
        } else {
            format!("{label}_")
        };
        let mut next_label = car
            .liveries
            .iter()
            .filter_map(|l| {
                let (p, n) = split(l.label.as_deref().unwrap_or(""));
                p.eq_ignore_ascii_case(&label_prefix).then_some(n).flatten()
            })
            .max()
            .unwrap_or(next - 1)
            + 1;
        while ws
            .labels
            .get(&format!("{label_prefix}{next_label}"))
            .is_some()
        {
            next_label += 1;
        }
        Self {
            model_prefix: prefix,
            next_number: next,
            label_prefix,
            next_label_number: next_label,
            literal_labels: label.chars().any(char::is_whitespace),
        }
    }
    pub fn model_name(&self) -> String {
        format!("{}{}", self.model_prefix, self.next_number)
    }
    pub fn label(&self, text: &str) -> String {
        if self.literal_labels {
            text.into()
        } else {
            format!("{}{}", self.label_prefix, self.next_label_number)
        }
    }
    /// New and replacement items both need a fresh key: existing keys can be shared by other cars.
    pub(crate) fn take_label(
        &mut self,
        existing: &garagekit_meta::labels::LabelIndex,
        reserved: &std::collections::HashSet<String>,
        text: &str,
    ) -> String {
        if self.literal_labels {
            return text.into();
        }
        while reserved.contains(&self.label(text).to_ascii_lowercase())
            || existing.get(&self.label(text)).is_some()
        {
            self.next_label_number += 1;
        }
        let label = self.label(text);
        self.next_label_number += 1;
        label
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replacements_do_not_reuse_another_cars_label() {
        let mut n = Naming {
            model_prefix: "car_liv".into(),
            next_number: 2,
            label_prefix: "LSPD_LIV_".into(),
            next_label_number: 1,
            literal_labels: false,
        };
        let mut labels = garagekit_meta::labels::LabelIndex::default();
        labels.insert_key("LSPD_LIV_1", "Another car".into());
        let chosen = n.take_label(&labels, &std::collections::HashSet::new(), "My replacement");
        assert_eq!(chosen, "LSPD_LIV_2");
        labels.insert_key(&chosen, "My replacement".into());
        assert_eq!(labels.get("LSPD_LIV_1"), Some("Another car"));
        assert_eq!(labels.get(&chosen), Some("My replacement"));
    }
    #[test]
    fn names() {
        assert!(valid_model_name("car_livery-4"));
        for s in ["", "../foo", "a.yft", "two words", "CON:"] {
            assert!(!valid_model_name(s));
        }
        assert_eq!(split("car_007"), ("car_", Some(7)));
    }
}
