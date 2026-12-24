//! The built-in guide: short answers to the questions people ask first.

use egui::Ui;

use crate::app::DownweaveApp;
use crate::dialogs::{FORM_W, dialog, footer, scroll_body};
use crate::icons::Icon;
use crate::lang::RichText;
use crate::widgets::{self, ButtonKind};

/// A page of the guide: its title, then questions with their answers.
type HelpPage = (&'static str, &'static [(&'static str, &'static str)]);

pub const PAGES: [HelpPage; 3] = [
    (
        "Getting started",
        &[
            (
                "How do I download something?",
                "Copy its link, then press Ctrl+V in Downweave or click Add. You can also drop links or a text file with links onto the window. With the browser extension, downloads you start in the browser come here by themselves.",
            ),
            (
                "How do I connect my browser?",
                "Open Settings, then Browser, pick your browser and follow the steps. It takes about a minute. The dot at the bottom of the window turns green when it works.",
            ),
            (
                "Where do my files go?",
                "Into your download folder, in a sub-folder for each kind of file (Video, Music, Archives\u{2026}). Change both under Settings, General. To find a file later, select it and choose Show in folder.",
            ),
            (
                "Can I turn the computer off in the middle?",
                "Yes. Progress is saved every few seconds. When Downweave opens again, unfinished downloads go on from where they stopped, if the site allows it. \u{201c}Can't be paused\u{201d} on a download means that site doesn't.",
            ),
            (
                "Does it keep running when I close the window?",
                "That is your choice: Settings, General, Closing the window. While it keeps running, downloads go on and the browser can still hand it new ones.",
            ),
            (
                "What is a queue?",
                "A list of downloads that run one after another, with their own limit and hours, for example large files at night. You only need the Main queue to begin with.",
            ),
        ],
    ),
    (
        "When a download fails",
        &[
            (
                "The link has expired, or the site refuses it",
                "Many links work only for a short time. Choose Refresh link: Downweave opens the page the file came from, and when you click download there again, it goes on with the part it already has.",
            ),
            (
                "It says the site sent a web page instead of the file",
                "The site probably wants you to sign in or press a button first. Open the page in your browser and start the download there.",
            ),
            (
                "Connection lost",
                "You don't have to do anything. Downweave keeps trying and goes on by itself when the internet is back.",
            ),
            (
                "The disk is full, or the folder can't be used",
                "Free some space, or choose another folder in the download's Properties, then press Resume. What was downloaded stays.",
            ),
            (
                "It is slower than I expect",
                "Look for a speed limit at the bottom of the window, and at how many downloads run at once. Some sites limit each visitor; Downweave can't go faster than the site allows.",
            ),
            (
                "Start over or Resume?",
                "Resume goes on with the part you have. Start over throws that part away and downloads the whole file again; use it when a finished file turns out to be damaged.",
            ),
        ],
    ),
    (
        "What the words mean",
        &[
            (
                "Connections",
                "How many parts of one file are fetched at the same time. More is often faster, up to what the site allows.",
            ),
            ("Source page", "The page a link was on. Some sites only give out a file when you come from their page."),
            (
                "Mirror",
                "The same file on another server. Downweave can use several at once, or switch when one stops working.",
            ),
            (
                "Checksum",
                "A fingerprint some sites publish beside a file. Paste it in Properties and Downweave checks that the file arrived unchanged.",
            ),
            (
                "Proxy",
                "A computer between you and the internet. You only need one if your office or provider told you so.",
            ),
            (
                "yt-dlp and ffmpeg",
                "Free helper programs that find the video on a page, and join its picture and sound into one file.",
            ),
            (
                "KB, MB, GB",
                "Sizes. 1 GB is about a thousand MB, and 1 MB about a thousand KB. An hour of HD video is roughly 1 to 3 GB.",
            ),
        ],
    ),
];

impl DownweaveApp {
    pub fn help_window(&mut self, ctx: &egui::Context) {
        let Some(mut page) = self.help_open else { return };
        let p = self.palette;
        let mut close = false;
        let m = dialog(ctx, &p, "downweave-help", FORM_W, Icon::Info, "Help", |ui| {
            let tabs: Vec<(usize, &str)> = PAGES.iter().enumerate().map(|(i, (title, _))| (i, *title)).collect();
            widgets::segmented(ui, &mut page, &tabs, &p);
            scroll_body(ui, |ui: &mut Ui| {
                for (question, answer) in PAGES[page].1 {
                    ui.add_space(4.0);
                    let title = RichText::new(*question).family(crate::theme::semi()).color(p.text);
                    ui.add(egui::Label::new(title).wrap());
                    ui.add(egui::Label::new(RichText::new(*answer).color(p.text_dim)).wrap());
                }
            });
            footer(ui, |ui| {
                close = widgets::button(ui, ButtonKind::Primary, None, "Close", true, &p).clicked();
            });
        });
        self.help_open = (!close && !m.should_close()).then_some(page);
    }
}
