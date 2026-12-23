//! Pages in a real browser.

use std::path::PathBuf;

use blance_testkit::{Browser, Look, Page};

use super::Stage;

/// The sizes of 50-web.md 0.11.
const WIDTHS: [u32; 4] = [320, 360, 768, 1_360];

impl Stage {
    /// A page of the browser in which this customer has signed in, or nobody.
    pub async fn page(&self, browser: &Browser, look: Look, name: Option<&str>) -> Page {
        let page = browser.page(look).await;
        if let Some(name) = name {
            page.goto(&format!("{}/test/in/{name}", self.url)).await;
            page.take_problems().await;
        }
        page
    }

    /// Looks at one address in four sizes, light and dark, with and without scripts. Ends the test when it does not
    /// answer with `status`, scrolls sideways, or when the browser complains: about the policy, a script or a file.
    pub async fn walk(&self, page: &Page, path: &str, status: u16) {
        for scripts in [true, false] {
            for width in WIDTHS {
                for dark in [false, true] {
                    self.glance_at(page, path, status, (width, dark, scripts)).await;
                }
            }
        }
        // As a page begins, with scripts.
        page.look(&Look::desktop()).await;
    }

    /// The same in four combinations: every size once, light and dark with and without scripts.
    pub async fn glance(&self, page: &Page, path: &str, status: u16) {
        for look in [(320, false, true), (360, true, false), (768, true, true), (1_360, false, false)] {
            self.glance_at(page, path, status, look).await;
        }
        page.look(&Look::desktop()).await;
    }

    async fn glance_at(&self, page: &Page, path: &str, status: u16, (width, dark, scripts): (u32, bool, bool)) {
        let look = Look { dark, scripts, phone: width < 700, ..Look::size(width, 860) };
        page.look(&look).await;
        page.take_problems().await;
        let got = page.goto(&format!("{}{path}", self.url)).await;
        let at = format!("{path} at {width} px, dark {dark}, scripts {scripts}");
        assert_eq!(got, status, "{at}");
        assert!(!page.scrolls_sideways().await, "{at} scrolls sideways");
        let problems = page.take_problems().await;
        // The console repeats a status that is no 200 as an error.
        let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
        let real: Vec<_> = problems.iter().filter(|p| status == 200 || !p.contains(&status.to_string())).collect();
        assert!(real.is_empty(), "{at}: {real:#?}");
    }

    /// Pictures of the page as it stands, at 1360 and 390 px, light and dark, when `BLANCE_LOOK` names a folder.
    pub async fn picture(&self, page: &Page, name: &str) {
        let Some(folder) = std::env::var_os("BLANCE_LOOK").map(PathBuf::from) else { return };
        std::fs::create_dir_all(&folder).unwrap();
        // What is seen at once.
        for (width, height) in [(1_360, 860), (768, 1_024)] {
            page.look(&Look::size(width, height)).await;
            std::fs::write(folder.join(format!("{name}-{width}-view.png")), page.screenshot().await).unwrap();
        }
        for (size, look) in [("1360", Look::desktop()), ("390", Look::phone())] {
            for (theme, look) in [("light", look.clone()), ("dark", look.dark())] {
                page.look(&look).await;
                let file = folder.join(format!("{name}-{size}-{theme}.png"));
                std::fs::write(file, page.screenshot_whole().await).unwrap();
            }
        }
    }
}
