//! Sign-in in the browser (spec §9.1): moved into the shared
//! `ocw_ui::browser::account` (spec 14 Phase 4, 4Q: the workshop app signs
//! in the same way); the page start and the menu's Account page are the
//! same in both browser apps.

pub use ocw_ui::browser::account::*;

#[cfg(test)]
mod tests {
    use super::*;

    /// The redirect's code comes back to the page with the saved query:
    /// the page's own accounts server again (spec 9.2 H3).
    #[test]
    fn the_page_config_names_the_accounts_server() {
        use ocw_client::public::PUBLIC_ACCOUNT_SERVER as PUBLIC;
        let cfg = crate::page_config::PageConfig::parse(
            r#"{"channel": "preview", "signin": "https://ocw.newk.it:44433/id"}"#,
        )
        .unwrap();
        assert_eq!(
            page_issuer("together=1", cfg.account_server()).as_deref(),
            Some(PUBLIC)
        );
    }
}
