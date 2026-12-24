//! Statistics page.

use std::collections::HashMap;

use downweave_core::util::{format_bytes, format_duration, format_speed, format_timestamp, now_unix};
use downweave_core::{Category, Status};
use egui::{Align, Layout, Margin, Ui, vec2};

use crate::app::DownweaveApp;
use crate::icons::Icon;
use crate::lang::RichText;
use crate::widgets::{self, part};

impl DownweaveApp {
    pub fn stats_page(&mut self, ui: &mut Ui) {
        let p = self.palette;
        let s = self.snap.stats.clone();
        let now = now_unix();
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            egui::Frame::new().inner_margin(Margin { left: 20, right: 20, top: 12, bottom: 20 }).show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 6.0);
                ui.horizontal(|ui| {
                    widgets::page_title(ui, "Statistics", &p);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("Stored only on this device, never sent anywhere")
                                .size(crate::theme::size::SM)
                                .color(p.text_dim),
                        );
                        widgets::icon(ui, Icon::Lock, 13.0, p.green);
                    });
                });
                let since = if s.first_seen > 0 {
                    format!("Counting since {}", &format_timestamp(s.first_seen)[..10])
                } else {
                    "Nothing downloaded yet".to_owned()
                };
                ui.label(RichText::new(since).size(crate::theme::size::SM).color(p.text_dim));
                ui.add_space(12.0);

                let success = s.success_rate();
                let stat = |label, value, sub| widgets::Stat { label, value, sub, alert: false, tip: "" };
                let figures = [
                    stat(
                        "Total downloaded",
                        format_bytes(s.total_bytes),
                        format!("{} this month", format_bytes(s.month_total(now))),
                    ),
                    stat("Today", format_bytes(s.today(now)), "since midnight".to_owned()),
                    stat(
                        "Completed",
                        s.completed.to_string(),
                        match success {
                            Some(r) => format!("{:.1}% succeed \u{00b7} {} failed", r * 100.0, s.failed),
                            None => format!("{} failed", s.failed),
                        },
                    ),
                    stat(
                        "Peak speed",
                        format_speed(s.peak_speed),
                        format!(
                            "average {} \u{00b7} {} active",
                            format_speed(s.average_speed()),
                            format_duration(s.active_secs as u64)
                        ),
                    ),
                ];
                widgets::stat_strip(ui, &figures, &p);
                ui.add_space(16.0);

                let wide = ui.available_width() > 900.0;
                let days_chart = |ui: &mut Ui| {
                    part(ui, &p, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(18.0);
                            widgets::caption(ui, "Last 30 days", &p);
                        });
                        widgets::day_bars(ui, &s.recent_days(30, now), &p, 160.0);
                    });
                };
                let history = self.snap.history.clone();
                let speed = self.snap.speed;
                let live_chart = |ui: &mut Ui| {
                    part(ui, &p, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(18.0);
                            widgets::caption(ui, "Live throughput, last minute", &p);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format_speed(speed)).family(crate::theme::semi()).color(p.accent),
                                );
                            });
                        });
                        widgets::area_chart(ui, &history, vec2(ui.available_width(), 160.0), p.accent, &p);
                    });
                };
                if wide {
                    ui.spacing_mut().item_spacing.x = 32.0;
                    ui.columns_const(|[a, b]: &mut [Ui; 2]| {
                        days_chart(a);
                        live_chart(b);
                    });
                } else {
                    days_chart(ui);
                    live_chart(ui);
                }
                part(ui, &p, |ui| {
                    // As many months as fit the page.
                    let (title, days) = if wide { ("The last 12 months", 364) } else { ("The last 6 months", 182) };
                    widgets::caption(ui, title, &p);
                    ui.add_space(4.0);
                    egui::ScrollArea::horizontal().id_salt("heatmap").show(ui, |ui| {
                        widgets::heatmap(ui, &s.recent_days(days, now), &p);
                    });
                });
                let categories = self.category_rows();
                let hosts = self.host_rows();
                let breakdown = |ui: &mut Ui, title: &str, rows: &[(String, Option<Category>, usize, u64)]| {
                    part(ui, &p, |ui| {
                        widgets::caption(ui, title, &p);
                        ui.add_space(4.0);
                        if rows.is_empty() {
                            ui.label(RichText::new("Nothing yet").color(p.text_dim));
                        }
                        let max = rows.iter().map(|r| r.3).max().unwrap_or(1).max(1);
                        for (name, cat, n, bytes) in rows {
                            let color = p.accent;
                            widgets::split_row(
                                ui,
                                |ui| {
                                    if let Some(c) = cat {
                                        widgets::icon(ui, Icon::for_category(*c), 14.0, p.text_dim);
                                    }
                                    ui.add(egui::Label::new(RichText::new(name).color(p.text)).truncate());
                                },
                                |ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{n} {} · {}",
                                            if *n == 1 { "download" } else { "downloads" },
                                            format_bytes(*bytes)
                                        ))
                                        .size(12.0)
                                        .color(p.text_dim),
                                    );
                                },
                            );
                            widgets::share_bar(ui, *bytes as f32 / max as f32, color, &p);
                            ui.add_space(4.0);
                        }
                    });
                };
                if wide {
                    ui.spacing_mut().item_spacing.x = 32.0;
                    ui.columns_const(|[a, b]: &mut [Ui; 2]| {
                        breakdown(a, "By category", &categories);
                        breakdown(b, "Top sources", &hosts);
                    });
                } else {
                    breakdown(ui, "By category", &categories);
                    breakdown(ui, "Top sources", &hosts);
                }
            });
        });
    }

    fn category_rows(&self) -> Vec<(String, Option<Category>, usize, u64)> {
        let mut rows: Vec<_> = self
            .cfg
            .categories()
            .into_iter()
            .map(|c| {
                let (n, bytes) = self
                    .snap
                    .downloads
                    .iter()
                    .filter(|d| d.category == c)
                    .fold((0, 0), |(n, b), d| (n + 1, b + d.downloaded));
                (self.cfg.category_label(c), Some(c), n, bytes)
            })
            .filter(|r| r.2 > 0)
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.3));
        rows
    }

    fn host_rows(&self) -> Vec<(String, Option<Category>, usize, u64)> {
        let mut map: HashMap<String, (usize, u64)> = HashMap::new();
        for d in self.snap.downloads.iter().filter(|d| d.status != Status::Failed) {
            let host = d.url.split("://").nth(1).and_then(|r| r.split(['/', '?', ':']).next()).unwrap_or("").to_owned();
            let e = map.entry(host).or_default();
            e.0 += 1;
            e.1 += d.downloaded;
        }
        let mut rows: Vec<_> = map.into_iter().map(|(h, (n, b))| (h, None, n, b)).collect();
        rows.sort_by_key(|r| std::cmp::Reverse(r.3));
        rows.truncate(6);
        rows
    }
}
