use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use cosmic::cosmic_theme::palette::WithAlpha;
use cosmic::dialog::file_chooser::FileFilter;
use cosmic::dialog::file_chooser::open::Dialog;
use cosmic::iced::alignment::Vertical;
use cosmic::iced::widget::{column, row};
use cosmic::iced::{Background, Border, Length, Padding};
use cosmic::prelude::*;
use cosmic::widget::space::{self, horizontal};
use cosmic::widget::{Space, button, container, icon, slider, text, text_input};
use cosmic::{Element, Task, theme};
use iced_video_player::{Position, Video, VideoPlayer};
use tracing::{debug, error};
use url::Url;

use crate::core::videos;
use crate::ui::gst_video;
use crate::ui::widgets::video_timeline::{TimelineEvent, VideoTimeline};

use super::widgets::video_timeline;

#[derive(Debug)]
pub struct VideoEditor {
    pub video: Option<Video>,
    core_video: Option<videos::Video>,
    title: String,
    editing: bool,
    position: f64,
    last_seek: Instant,
    timestamp_text: String,
    pretrim_position: Option<f64>,
    dragging: Option<video_timeline::Handle>,
}

pub enum Action {
    Task(Task<Message>),
    UpdateVideo(videos::Video),
    None,
}

#[derive(Debug, Clone)]
pub enum Message {
    ChangeVideo(videos::Video),
    Update(videos::Video),
    ChangeTitle(String),
    PickVideo,
    Edit(bool),
    None,
    PauseVideo,
    UpdateVideoFile(videos::Video),
    VideoPos(f32),
    SetStart(f32),
    SetEnd(f32),
    Volume(f64),
    NewFrame,
    Timeline(TimelineEvent),
}

impl VideoEditor {
    #[must_use]
    pub fn new() -> Self {
        Self {
            video: None,
            core_video: None,
            title: "Death was Arrested".to_string(),
            editing: false,
            position: 0.0,
            last_seek: Instant::now(),
            timestamp_text: String::new(),
            pretrim_position: None,
            dragging: None,
        }
    }
    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::ChangeVideo(video) => {
                self.update_entire_video(&video);
            }
            Message::ChangeTitle(title) => {
                self.title.clone_from(&title);
                if let Some(video) = &self.core_video {
                    let mut video = video.clone();
                    video.title = title;
                    return self.update(Message::Update(video));
                }
            }
            Message::Edit(edit) => {
                self.editing = edit;
            }
            Message::PauseVideo => {
                if let Some(video) = &mut self.video {
                    let paused = video.paused();
                    video.set_paused(!paused);
                }
            }
            Message::Update(video) => {
                return Action::UpdateVideo(video);
            }
            Message::VideoPos(position) => {
                if let Some(video) = self.video.as_mut()
                    && self
                        .last_seek
                        .checked_add(Duration::from_millis(50))
                        .is_some_and(|time| Instant::now() > time)
                {
                    self.seek(position);
                }
            }
            Message::PickVideo => {
                let video_id = self.core_video.as_ref().map(|v| v.id).unwrap_or_default();
                let task = Task::perform(pick_video(), move |video_result| {
                    video_result.map_or(Message::None, |video| {
                        let mut video = videos::Video::from(video);
                        video.id = video_id;
                        Message::UpdateVideoFile(video)
                    })
                });
                return Action::Task(task);
            }
            Message::UpdateVideoFile(video) => {
                self.update_entire_video(&video);
                return Action::UpdateVideo(video);
            }
            Message::NewFrame => {
                if let Some(video) = &self.video
                    && self.position >= 0.0
                    && video.position().as_secs_f64() != 0.0
                {
                    self.position = video.position().as_secs_f64();
                    debug!(current_position = self.position, "In NewFrame");
                }
                self.update_timestamp();
                if self.core_video.as_ref().is_some_and(|core_video| {
                    core_video
                        .end_time
                        .is_some_and(|time| (time - self.position as f32).abs() <= 0.03)
                }) {
                    return self.update(Message::PauseVideo);
                }
            }
            Message::SetStart(time) => {
                if let Some(video) = &mut self.core_video {
                    let time = if time > 0.0 { time } else { 0.0 };
                    video.start_time = Some(time);
                    return Action::UpdateVideo(video.clone());
                }
            }
            Message::SetEnd(time) => {
                if let Some(video) = &mut self.core_video
                    && let Some(iced_video) = &self.video
                {
                    if time > 0.0 && time <= iced_video.duration().as_secs_f32() {
                        video.end_time = Some(time);
                    } else {
                        video.end_time = None;
                    };
                    return Action::UpdateVideo(video.clone());
                }
            }
            Message::Volume(volume) => {
                if let Some(video) = &mut self.video {
                    video.set_volume(volume);
                }
            }
            Message::Timeline(TimelineEvent::Released(handle)) => match handle {
                video_timeline::Handle::Start | video_timeline::Handle::End => {
                    if let Some(pretrim_position) = &self.pretrim_position {
                        self.seek(*pretrim_position as f32);
                    }
                    self.dragging = None;
                    self.pretrim_position = None;
                }
                video_timeline::Handle::Playhead => (),
            },
            Message::Timeline(TimelineEvent::TrimEnd(time)) => {
                if self.dragging.is_some() && self.pretrim_position.is_some() {
                    let _ = self.update(Message::VideoPos(time));
                }
                return self.update(Message::SetEnd(time));
            }
            Message::Timeline(TimelineEvent::TrimStart(time)) => {
                if self.dragging.is_some() && self.pretrim_position.is_some() {
                    let _ = self.update(Message::VideoPos(time));
                }
                return self.update(Message::SetStart(time));
            }
            Message::Timeline(TimelineEvent::Pressed(handle)) => match handle {
                video_timeline::Handle::Start | video_timeline::Handle::End => {
                    self.dragging = Some(handle);
                    self.pretrim_position = Some(self.position);
                }
                video_timeline::Handle::Playhead => (),
            },
            Message::Timeline(TimelineEvent::Seek(time)) => {
                return self.update(Message::VideoPos(time));
            }
            Message::None => (),
        }
        Action::None
    }

    pub fn view(&self) -> Element<Message> {
        let video_elements = if let Some(video) = &self.video
            && let Some(core_video) = &self.core_video
        {
            let play_button = button::icon(if video.paused() {
                icon::from_name("media-playback-start-symbolic")
            } else {
                icon::from_name("media-playback-pause-symbolic")
            })
            .icon_size(cosmic::theme::spacing().space_xxl)
            .on_press(Message::PauseVideo)
            .tooltip(if self.video.as_ref().is_some_and(|video| video.paused()) {
                "Play"
            } else {
                "Pause"
            })
            .padding(
                Padding::ZERO
                    .vertical(cosmic::theme::spacing().space_m)
                    .horizontal(cosmic::theme::spacing().space_xxl),
            )
            .apply(container)
            .center_x(Length::Fill);
            let position_text = text(&self.timestamp_text);
            let start_time = core_video.start_time.unwrap_or(0.0);
            let start_label = format_time(start_time as f64);

            let start_spin = spinner(start_label, start_time, Message::SetStart);
            let end_time = core_video
                .end_time
                .and_then(|time| if time > 0.0 { Some(time) } else { None })
                .unwrap_or(video.duration().as_secs_f32());
            let end_label = format_time(end_time as f64);
            let end_spin = spinner(end_label, end_time as f32, Message::SetEnd);
            let trim_controls = row![start_spin, end_spin]
                .spacing(cosmic::theme::spacing().space_l)
                .apply(container)
                .padding(Padding::ZERO.right(cosmic::theme::spacing().space_m))
                .align_right(Length::Fill);
            let volume = slider(0.0..=1.0, video.volume(), Message::Volume)
                .step(0.01)
                .width(Length::Fill);
            let left_controls = row![position_text, volume]
                .spacing(cosmic::theme::spacing().space_m)
                .apply(container)
                .padding(Padding::ZERO.left(cosmic::theme::spacing().space_m))
                .align_left(Length::Fill);
            let controls_row = row![left_controls, play_button, trim_controls]
                .align_y(Vertical::Center)
                .spacing(cosmic::theme::spacing().space_m);
            let video_timeline = VideoTimeline::new(video)
                .start(start_time)
                .end(end_time)
                .on_event(Message::Timeline);
            let column = column![video_timeline, controls_row];
            column.apply(container)
        } else {
            container(horizontal())
        };

        let video_player = self
            .video
            .as_ref()
            .map_or_else(
                || Space::new().apply(container),
                |video| {
                    VideoPlayer::new(video)
                        .on_new_frame(Message::NewFrame)
                        .apply(container)
                },
            )
            .center(Length::Fill);

        let video_section = column![video_player, video_elements]
            .spacing(cosmic::theme::spacing().space_s);
        let column = column![
            self.toolbar(),
            container(video_section).center_x(Length::FillPortion(2))
        ]
        .spacing(theme::active().cosmic().space_l());
        column.into()
    }

    fn toolbar(&self) -> Element<Message> {
        let title_box =
            text_input("Title...", &self.title).on_input(Message::ChangeTitle);

        let video_selector =
            button::icon(icon::from_name("folder-videos-symbolic").scale(2))
                .label("Video")
                .tooltip("Select a video")
                .on_press(Message::PickVideo)
                .padding(10);

        row![
            text::body("Title:"),
            title_box,
            space::horizontal(),
            video_selector
        ]
        .align_y(Vertical::Center)
        .spacing(10)
        .into()
    }

    pub const fn editing(&self) -> bool {
        self.editing
    }

    fn update_entire_video(&mut self, video: &videos::Video) {
        debug!(?video);
        let Ok(url) = Url::from_file_path(video.path.clone()) else {
            self.video = None;
            self.title.clone_from(&video.title);
            self.core_video = Some(video.clone());
            return;
        };

        let settings = gst_video::VideoSettings {
            mute: false,
            framerate: 60,
            appsink_name: "lumina_video".to_string(),
            preview: false,
        };

        let Ok(mut player_video) = gst_video::create_video(&url, &settings) else {
            self.video = None;
            self.title = format!("{}: {}", String::from("Video Missing"), &video.title);
            self.core_video = Some(video.clone());
            return;
        };

        player_video.set_paused(true);
        let start = video.start_time.map_or(Duration::ZERO, |time| {
            if time < 0.0 {
                Duration::ZERO
            } else {
                Duration::from_secs_f32(time)
            }
        });
        if let Err(e) = player_video.seek(start, false) {
            error!(?e);
        }
        self.video = Some(player_video);
        self.title.clone_from(&video.title);
        self.core_video = Some(video.clone());
        self.position = 0.0;
        self.update_timestamp();
    }

    fn update_timestamp(&mut self) {
        if let Some(video) = self.video.as_ref() {
            let position_seconds = self.position;
            let duration_seconds = video.duration().as_secs_f64();
            let formatted = format!(
                "{} / {}",
                format_time(position_seconds),
                format_time(duration_seconds)
            );
            self.timestamp_text = formatted;
        }
    }

    fn seek(&mut self, mut position: f32) {
        let Some(video) = &mut self.video else { return };
        let state_position = position as f64;
        let pausing = video.paused();
        video.set_paused(true);
        if position < 0.0 {
            position = 0.0
        }
        let position = Position::Time(std::time::Duration::from_secs_f32(position));
        match video.seek(position, false) {
            Ok(_) => {
                self.last_seek = Instant::now();
                self.position = state_position;
            }
            Err(e) => {
                error!(?e);
            }
        }
        video.set_paused(pausing);
        self.update_timestamp();
    }
}
fn spinner<'a>(
    label: String,
    value: f32,
    on_press: impl Fn(f32) -> Message,
) -> Element<'a, Message> {
    const UP_ICON: &[u8] = include_bytes!("../../../../res/icons/caret-up.svg");
    const DOWN_ICON: &[u8] = include_bytes!("../../../../res/icons/caret-down.svg");
    let up_button = button::custom(
        icon::from_svg_bytes(UP_ICON)
            .symbolic(true)
            .icon()
            .class(theme::Svg::custom(|t| cosmic::widget::svg::Style {
                color: Some(if t.cosmic().is_dark {
                    t.cosmic().palette.neutral_10.into()
                } else {
                    t.cosmic().palette.neutral_0.into()
                }),
            }))
            .size(15),
    )
    .on_press((on_press)(value + 1.0))
    .padding(0);
    let down_button = button::custom(
        icon::from_svg_bytes(DOWN_ICON)
            .symbolic(true)
            .icon()
            .class(theme::Svg::custom(|t| cosmic::widget::svg::Style {
                color: Some(if t.cosmic().is_dark {
                    t.cosmic().palette.neutral_10.into()
                } else {
                    t.cosmic().palette.neutral_0.into()
                }),
            }))
            .size(15),
    )
    .on_press((on_press)(value - 1.0))
    .padding(0);
    let buttons = column![up_button, down_button];
    let text = text(label).size(18);
    row![text, buttons]
        .align_y(Vertical::Center)
        .spacing(cosmic::theme::spacing().space_xxl)
        .apply(container)
        .padding(
            Padding::ZERO
                .horizontal(cosmic::theme::spacing().space_s)
                .vertical(cosmic::theme::spacing().space_s),
        )
        .style(|theme| {
            container::Style::default()
                .background(Background::Color(
                    theme
                        .cosmic()
                        .background(false)
                        .component
                        .base
                        .with_alpha(0.25)
                        .into(),
                ))
                .border(
                    Border::default()
                        .rounded(theme.cosmic().radius_s())
                        .width(3)
                        .color(theme.cosmic().primary_component_divider()),
                )
        })
        .into()
}

pub fn format_time(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Default for VideoEditor {
    fn default() -> Self {
        Self::new()
    }
}

async fn pick_video() -> Result<PathBuf, VideoError> {
    let dialog = Dialog::new().title("Choose a video...");
    let bg_filter = FileFilter::new("Videos")
        .extension("mp4")
        .extension("webm")
        .extension("mkv");
    dialog
        .filter(bg_filter)
        .directory(dirs::home_dir().expect("oops"))
        .open_file()
        .await
        .map_err(|e| {
            error!(?e);
            VideoError::DialogClosed
        })
        .map(|file| file.url().to_file_path().expect("Should be a file here"))
    // rfd::AsyncFileDialog::new()
    //     .set_title("Choose a background...")
    //     .add_filter(
    //         "Images and Videos",
    //         &["png", "jpeg", "mp4", "webm", "mkv", "jpg", "mpeg"],
    //     )
    //     .set_directory(dirs::home_dir().unwrap())
    //     .pick_file()
    //     .await
    //     .ok_or(VideoError::BackgroundDialogClosed)
    //     .map(|file| file.path().to_owned())
}

#[derive(Debug, Clone)]
pub enum VideoError {
    DialogClosed,
    IOError(io::ErrorKind),
}

#[cfg(test)]
mod test {
    use super::*;
    use miette::{IntoDiagnostic, Result, miette};
    use pretty_assertions::assert_eq;

    #[test]
    fn test_drag_seek() -> Result<()> {
        let mut editor = VideoEditor::new();
        let video = videos::Video {
            title: "Hello World".into(),
            path: PathBuf::from("../../res/bigbuckbunny.mp4")
                .canonicalize()
                .into_diagnostic()?,
            ..Default::default()
        };
        editor.update(Message::ChangeVideo(video));
        let _video = editor.video.as_ref().ok_or(miette!("No video."))?;
        assert_eq!(editor.title, "Hello World".to_string());
        // we need to wait, else seeking will not apply
        std::thread::sleep(Duration::from_millis(100));
        editor.update(Message::Timeline(TimelineEvent::Pressed(
            video_timeline::Handle::Playhead,
        )));
        editor.update(Message::Timeline(TimelineEvent::Seek(32.0)));
        assert_eq!(editor.position, 32.0);
        editor.update(Message::Timeline(TimelineEvent::Released(
            video_timeline::Handle::Playhead,
        )));
        // we need to wait, else seeking will not apply
        std::thread::sleep(Duration::from_millis(100));
        editor.update(Message::Timeline(TimelineEvent::Pressed(
            video_timeline::Handle::Start,
        )));
        assert_eq!(editor.dragging, Some(video_timeline::Handle::Start));
        assert_eq!(editor.pretrim_position, Some(32.0));
        editor.update(Message::Timeline(TimelineEvent::TrimStart(5.0)));
        assert_eq!(editor.dragging, Some(video_timeline::Handle::Start));
        assert_eq!(editor.pretrim_position, Some(32.0));
        assert_eq!(editor.position, 5.0);
        editor.update(Message::Timeline(TimelineEvent::Released(
            video_timeline::Handle::Start,
        )));
        assert_eq!(editor.position, 32.0);
        // we need to wait, else seeking will not apply
        std::thread::sleep(Duration::from_millis(100));
        editor.update(Message::Timeline(TimelineEvent::Pressed(
            video_timeline::Handle::End,
        )));
        assert_eq!(editor.dragging, Some(video_timeline::Handle::End));
        assert_eq!(editor.pretrim_position, Some(32.0));
        editor.update(Message::Timeline(TimelineEvent::TrimEnd(5.0)));
        assert_eq!(editor.dragging, Some(video_timeline::Handle::End));
        assert_eq!(editor.pretrim_position, Some(32.0));
        assert_eq!(editor.position, 5.0);
        editor.update(Message::Timeline(TimelineEvent::Released(
            video_timeline::Handle::End,
        )));
        assert_eq!(editor.position, 32.0);
        assert!(editor.dragging.is_none());
        assert!(editor.pretrim_position.is_none());
        Ok(())
    }
}
