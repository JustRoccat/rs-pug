pub fn tab(icon: &str, enabled: bool) -> String {
    if enabled {
        icon.to_owned()
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_icon_hides_when_icons_disabled() {
        assert_eq!(tab("*", true), "*");
        assert_eq!(tab("*", false), "");
        assert_eq!(tab("", true), "");
    }

    #[test]
    fn stock_tabs_have_no_builtin_icons() {
        for tab in crate::model::default_main_tabs() {
            assert!(tab.icon.is_empty(), "tab {} is text-only", tab.id);
        }
    }
}
