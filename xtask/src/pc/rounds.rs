use std::thread;
use std::time::Duration;

use rustle_core::i18n::Text;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Accessibility::{
    UIA_EditControlTypeId, UIA_GroupControlTypeId, UIA_MenuItemControlTypeId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_T, VK_TAB,
};

use super::desktop::{Control, Shown, point_at, right_click, strike, wait_for};
use super::hands::write;
use super::keyboard::{letter, stroke};
use super::pictures::{NAMED, REPLY, Tour};
use crate::util::XResult;

const MOST_STOPS: usize = 400;
const CAPTIONS: [i32; 2] = [150, 45];
const MENU_REACH: i32 = 80;
const NOTICE: Duration = Duration::from_secs(1);
const SESSIONS: [VIRTUAL_KEY; 2] = [VK_CONTROL, letter(b'1')];
const PAGES: [Page; 3] = [
    Page {
        show: [VK_CONTROL, letter(b'2')],
        tab: Text::TabJobs,
        create: Text::NewJob,
        fields: &JOB_FIELDS,
        choices: &JOB_CHOICES,
    },
    Page {
        show: [VK_CONTROL, letter(b'3')],
        tab: Text::TabControl,
        create: Text::NewHost,
        fields: &[
            Text::Name,
            Text::HostAddress,
            Text::HostUser,
            Text::HostPort,
        ],
        choices: &[Text::Authentication],
    },
    Page {
        show: [VK_CONTROL, letter(b'4')],
        tab: Text::TabAlias,
        create: Text::NewAlias,
        fields: &[Text::Name, Text::Command, Text::Description],
        choices: &[],
    },
];
const JOB_FIELDS: [Text; 4] = [
    Text::Name,
    Text::Description,
    Text::Command,
    Text::JobFolder,
];
const JOB_CHOICES: [Text; 3] = [Text::IfItFails, Text::JobRunIn, Text::JobSchedule];
const TWO_VARIABLES: &str = "echo {{hidden}} {{shown}}";
const IDLE_IN_EMPTY_FORMS: [Text; 4] = [Text::Save, Text::MoveUp, Text::MoveDown, Text::RemoveStep];

struct Page {
    show: [VIRTUAL_KEY; 2],
    tab: Text,
    create: Text,
    fields: &'static [Text],
    choices: &'static [Text],
}

/// Tells whether a control is a window button, drawn by the app or hidden by Windows, which Tab leaves out.
///
/// # Arguments
/// * `window` - Where the window is.
/// * `control` - The control.
///
/// # Returns
/// True in the top right corner or without a place.
fn is_caption(window: RECT, control: &Control) -> bool {
    let [width, height] = CAPTIONS;
    let drawn = control.area.right > control.area.left;
    !drawn || control.area.left >= window.right - width && control.area.top < window.top + height
}

/// Tells whether a control can be seen inside an area.
///
/// # Arguments
/// * `area` - The area.
/// * `control` - The control.
///
/// # Returns
/// True when its top left corner is inside.
fn starts_in(area: RECT, control: &Control) -> bool {
    (area.left..area.right).contains(&control.area.left)
        && (area.top..area.bottom).contains(&control.area.top)
}

impl Tour<'_> {
    /// Presses Tab and waits until something else has the keyboard.
    ///
    /// # Returns
    /// The control that has it now.
    ///
    /// # Errors
    /// Returns an error when nothing else takes it.
    fn next_stop(&self) -> XResult<Control> {
        let before = self.desktop.focused().map(|control| control.id);
        stroke(&[VK_TAB])?;
        wait_for("moving with Tab", REPLY, || {
            self.desktop
                .focused()
                .filter(|stop| Some(&stop.id) != before.as_ref())
        })
    }

    /// Presses Tab until a control of a given name has the keyboard.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Errors
    /// Returns an error when Tab never stops there.
    fn tab_to(&self, name: &str) -> XResult<()> {
        for _ in 0..MOST_STOPS {
            if self.next_stop()?.name == name {
                return Ok(());
            }
        }
        Err(format!("Tab never stops at \"{name}\""))
    }

    /// Goes round a window with Tab and notes its stops and the controls it misses.
    ///
    /// # Arguments
    /// * `window` - The window.
    /// * `idle` - The buttons that cannot be used now.
    /// * `within` - The part Tab stays in, or `None` for the whole window.
    ///
    /// # Returns
    /// Its stops.
    ///
    /// # Errors
    /// Returns an error when Tab does not come back to where it started.
    pub fn walk(
        &self,
        window: Shown,
        idle: &[Text],
        within: Option<RECT>,
    ) -> XResult<Vec<Control>> {
        let mut stops: Vec<Control> = Vec::new();
        while stops.len() < MOST_STOPS {
            let stop = self.next_stop()?;
            if stops.first().is_some_and(|first| first.id == stop.id) {
                self.note_missed(window, idle, within, &stops)?;
                return Ok(stops);
            }
            let line = format!("Tab {}\n", stop.name);
            self.names.borrow_mut().push_str(&line);
            stops.push(stop);
        }
        Err(format!("Tab made {MOST_STOPS} stops without coming back"))
    }

    /// Notes the controls where Tab did not stop.
    ///
    /// # Arguments
    /// * `window` - The window.
    /// * `idle` - The buttons that cannot be used now.
    /// * `within` - The part Tab stays in, or `None` for the whole window.
    /// * `stops` - Where it stopped.
    ///
    /// # Errors
    /// Returns an error when the window does not answer.
    fn note_missed(
        &self,
        window: Shown,
        idle: &[Text],
        within: Option<RECT>,
        stops: &[Control],
    ) -> XResult<()> {
        let area = window.area()?;
        let idle: Vec<&str> = idle.iter().map(|name| self.say(*name)).collect();
        let missed = self
            .desktop
            .controls(window)?
            .into_iter()
            .filter(|control| control.kind != UIA_MenuItemControlTypeId)
            .filter(|control| NAMED.contains(&control.kind) && !is_caption(area, control))
            .filter(|control| within.is_none_or(|within| starts_in(within, control)))
            .filter(|control| !idle.contains(&control.name.as_str()))
            .filter(|control| !stops.iter().any(|stop| stop.id == control.id))
            .map(|control| {
                let RECT { left, top, .. } = control.area;
                format!("Tab never stops at {} at {left},{top}", control.name)
            });
        self.problems.borrow_mut().extend(missed);
        Ok(())
    }

    /// Notes the fields that a screen reader calls anything but their labels, and the labels that name no field.
    ///
    /// # Arguments
    /// * `form` - The form's name.
    /// * `stops` - Where Tab stopped in it.
    /// * `labels` - The labels of its fields.
    fn note_names(&self, form: &str, stops: &[Control], labels: &[String]) {
        let fields: Vec<&String> = stops
            .iter()
            .filter(|stop| stop.kind == UIA_EditControlTypeId)
            .map(|stop| &stop.name)
            .collect();
        let strange = fields
            .iter()
            .filter(|name| !labels.contains(name))
            .map(|name| format!("{form} has a field called \"{name}\", which is no label"));
        let absent = labels
            .iter()
            .filter(|label| !fields.contains(label))
            .map(|label| format!("{form} has no field called \"{label}\""));
        self.problems.borrow_mut().extend(strange.chain(absent));
    }

    /// Notes the choices of a form that have no name and the titles that name no choice.
    ///
    /// # Arguments
    /// * `form` - The form's name.
    /// * `main` - The main window.
    /// * `area` - Where the form is. Only its sides count, as the choices may be scrolled out of it.
    /// * `titles` - The titles of its choices.
    ///
    /// # Errors
    /// Returns an error when the window does not answer.
    fn note_choices(&self, form: &str, main: Shown, area: RECT, titles: &[String]) -> XResult<()> {
        let choices: Vec<Control> = self
            .desktop
            .controls(main)?
            .into_iter()
            .filter(|control| control.kind == UIA_GroupControlTypeId)
            .filter(|control| (area.left..area.right).contains(&control.area.left))
            .collect();
        let nameless = choices
            .iter()
            .filter(|choice| choice.name.is_empty())
            .map(|choice| {
                let RECT { left, top, .. } = choice.area;
                format!("{form} has a choice without a name at {left},{top}")
            });
        let absent = titles
            .iter()
            .filter(|title| !choices.iter().any(|choice| choice.name == **title))
            .map(|title| format!("{form} has no choice called \"{title}\""));
        self.problems.borrow_mut().extend(nameless.chain(absent));
        Ok(())
    }

    /// Gives the texts of labels in the language of the tour.
    ///
    /// # Arguments
    /// * `labels` - The labels.
    ///
    /// # Returns
    /// Their texts.
    fn say_all(&self, labels: &[Text]) -> Vec<String> {
        labels
            .iter()
            .map(|label| self.say(*label).to_string())
            .collect()
    }

    /// Waits until a control of a given text has the keyboard.
    ///
    /// # Arguments
    /// * `name` - Its text.
    ///
    /// # Errors
    /// Returns an error when something else has it.
    fn has_keyboard(&self, name: Text) -> XResult<()> {
        self.keyboard_is_in(self.say(name))
    }

    /// Waits until a control of a given name has the keyboard.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Errors
    /// Returns an error when something else has it.
    fn keyboard_is_in(&self, name: &str) -> XResult<()> {
        wait_for(&format!("giving the keyboard to \"{name}\""), REPLY, || {
            self.desktop
                .focused()
                .filter(|control| control.name == name)
                .map(|_| ())
        })
    }

    /// Waits until a control is gone.
    ///
    /// # Arguments
    /// * `window` - The window it was in.
    /// * `name` - Its text.
    ///
    /// # Errors
    /// Returns an error when it stays.
    fn gone(&self, window: Shown, name: Text) -> XResult<()> {
        let name = self.say(name);
        wait_for(&format!("closing \"{name}\""), REPLY, || {
            let controls = self.desktop.controls(window).ok()?;
            (!controls.iter().any(|control| control.name == name)).then_some(())
        })
    }

    /// Goes round an open dialog twice with Tab.
    ///
    /// # Arguments
    /// * `buttons` - Its buttons.
    ///
    /// # Errors
    /// Returns an error when Tab leaves the dialog.
    fn stays_among(&self, buttons: [Text; 2]) -> XResult<()> {
        let names = buttons.map(|name| self.say(name));
        for _ in 0..2 * names.len() {
            let stop = self.next_stop()?;
            if !names.contains(&stop.name.as_str()) {
                return Err(format!("Tab left the dialog for \"{}\"", stop.name));
            }
        }
        Ok(())
    }

    /// Checks that the menu of a session stays open just below a point.
    ///
    /// # Arguments
    /// * `main` - The main window.
    /// * `y` - The point's distance from the top of the screen.
    ///
    /// # Errors
    /// Returns an error when it is not there.
    fn row_menu_at(&self, main: Shown, y: i32) -> XResult<()> {
        thread::sleep(NOTICE);
        let top = self.control(main, Text::Rename)?.area.top;
        if (y..y + MENU_REACH).contains(&top) {
            Ok(())
        } else {
            Err(format!("the menu asked for at {y} opened at {top}"))
        }
    }

    /// Opens the menus of two sessions one after the other with the mouse, then pins one with the keyboard.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when a menu is missing or far from its row.
    pub fn rows(&self, main: Shown) -> XResult<()> {
        strike(&[VK_CONTROL, VK_SHIFT, VK_T])?;
        let options = self.say(Text::SessionOptions);
        let mut rows = wait_for("a second session", REPLY, || {
            let mut rows = self.desktop.controls(main).ok()?;
            rows.retain(|control| control.name == options);
            (rows.len() == 2).then_some(rows)
        })?;
        rows.sort_by_key(|row| row.area.top);
        let window = main.area()?;
        for (row, inset) in rows.iter().zip([110, 60]) {
            let y = (row.area.top + row.area.bottom) / 2;
            point_at(window.left + inset, y)?;
            right_click()?;
            self.row_menu_at(main, y)?;
        }
        self.picture("row-menu", main)?;
        strike(&[VK_ESCAPE])?;
        self.gone(main, Text::Rename)?;
        point_at(window.right - 100, window.bottom - 100)?;
        strike(&SESSIONS)?;
        while self.next_stop()?.name != options {}
        let button = self.control_with_keyboard()?;
        strike(&[VK_RETURN])?;
        self.row_menu_at(main, button.area.top)?;
        self.picture("row-menu-by-keyboard", main)?;
        strike(&[VK_ESCAPE])?;
        self.has_keyboard(Text::SessionOptions)?;
        strike(&[VK_RETURN])?;
        self.control(main, Text::Pin)?;
        strike(&[VK_DOWN])?;
        strike(&[VK_RETURN])?;
        self.gone(main, Text::Pin)?;
        self.has_keyboard(Text::SessionOptions)
    }

    /// Reads what has the keyboard.
    ///
    /// # Returns
    /// The control.
    ///
    /// # Errors
    /// Returns an error when nothing has it.
    fn control_with_keyboard(&self) -> XResult<Control> {
        self.desktop
            .focused()
            .ok_or_else(|| "nothing has the keyboard".to_string())
    }

    /// Closes the pinned session, so that there is a history to delete, and keeps to the dialog that asks.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when the dialog loses the keyboard.
    pub fn delete_all(&self, main: Shown) -> XResult<()> {
        self.press(main, Text::CloseSession)?;
        thread::sleep(NOTICE);
        strike(&SESSIONS)?;
        self.walk(main, &[], None)?;
        self.press(main, Text::DeleteAll)?;
        self.control(main, Text::Cancel)?;
        let buttons = [Text::Cancel, Text::Delete];
        self.stays_among(buttons)?;
        strike(&[VK_CONTROL, VK_SHIFT, VK_SPACE])?;
        self.gone(main, Text::Quit)?;
        let [jobs, ..] = PAGES;
        strike(&jobs.show)?;
        self.stays_among(buttons)?;
        self.picture("delete-all", main)?;
        strike(&[VK_ESCAPE])?;
        self.gone(main, Text::Cancel)?;
        strike(&SESSIONS)?;
        self.has_keyboard(Text::Search)?;
        strike(&[VK_ESCAPE])
    }

    /// Uses an option of a form and waits until it gives the keyboard to the field it opens.
    ///
    /// # Arguments
    /// * `option` - The option.
    /// * `field` - The name of the field.
    ///
    /// # Errors
    /// Returns an error when the option or the field does not come.
    fn opens(&self, option: Text, field: &str) -> XResult<()> {
        self.tab_to(self.say(option))?;
        strike(&[VK_RETURN])?;
        self.keyboard_is_in(field)
    }

    /// Fills a job until its form shows one of each field, notes their names and leaves without saving.
    ///
    /// # Arguments
    /// * `main` - The main window, on the Jobs tab.
    /// * `form` - Where the form is.
    ///
    /// # Errors
    /// Returns an error when a field does not come or the keyboard is lost.
    fn whole_job(&self, main: Shown, form: RECT) -> XResult<()> {
        let inside = |group, label| format!("{}: {}", self.say(group), self.say(label));
        let retries = inside(Text::IfItFails, Text::PolicyRetry);
        let secret = self.say(Text::SecretValuePlaceholder);
        let variable = inside(Text::JobEnvironment, Text::Name);
        let value = inside(Text::JobEnvironment, Text::EnvValuePlaceholder);
        let every = inside(Text::JobSchedule, Text::ScheduleEvery);
        let cron = inside(Text::JobSchedule, Text::ScheduleCron);
        self.press(main, Text::NewJob)?;
        self.has_keyboard(Text::Name)?;
        self.tab_to(self.say(Text::Command))?;
        write(TWO_VARIABLES)?;
        self.opens(Text::PolicyRetry, &retries)?;
        self.tab_to(self.say(Text::SecretVariable))?;
        strike(&[VK_RETURN])?;
        self.opens(Text::SaveInKeychain, secret)?;
        self.opens(Text::AddEnvVar, &variable)?;
        self.opens(Text::ScheduleEvery, &every)?;
        let mut choices = self.say_all(&JOB_CHOICES);
        choices.push(every);
        self.note_choices("a whole job", main, form, &choices)?;
        self.opens(Text::ScheduleCron, &cron)?;
        self.picture("whole-job", main)?;
        let stops = self.walk(main, &IDLE_IN_EMPTY_FORMS, Some(form))?;
        let mut labels = self.say_all(&JOB_FIELDS);
        labels.extend(self.say_all(&[Text::DefaultValue, Text::SecretValuePlaceholder]));
        labels.extend([retries, variable, value, cron]);
        self.note_names("a whole job", &stops, &labels);
        strike(&[VK_ESCAPE])?;
        self.press(main, Text::Discard)?;
        self.gone(main, Text::Save)
    }

    /// Goes round the other tabs the sidebar shows and the form of each, and leaves a form and comes back.
    ///
    /// # Arguments
    /// * `main` - The main window.
    ///
    /// # Errors
    /// Returns an error when the keyboard is lost.
    pub fn pages(&self, main: Shown) -> XResult<()> {
        let shown = self.desktop.controls(main)?;
        for page in PAGES {
            let Page {
                show, tab, create, ..
            } = page;
            if !shown.iter().any(|control| control.name == self.say(tab)) {
                println!("pictures: the sidebar has no tab for \"{}\"", self.say(tab));
                continue;
            }
            strike(&show)?;
            self.has_keyboard(Text::Search)?;
            self.picture(&format!("{create:?}-tab"), main)?;
            self.walk(main, &[], None)?;
            self.press(main, create)?;
            let first = wait_for("a form", REPLY, || {
                self.desktop.focused().filter(|control| {
                    control.kind == UIA_EditControlTypeId && control.name != self.say(Text::Search)
                })
            })?;
            self.picture(&format!("{create:?}-form"), main)?;
            let back = self.control(main, Text::Back)?.area;
            let save = self.control(main, Text::Save)?.area;
            let form = RECT {
                left: back.left,
                top: back.top,
                right: save.right,
                bottom: save.bottom,
            };
            let stops = self.walk(main, &IDLE_IN_EMPTY_FORMS, Some(form))?;
            let name = format!("{create:?}");
            self.note_names(&name, &stops, &self.say_all(page.fields));
            self.note_choices(&name, main, form, &self.say_all(page.choices))?;
            strike(&SESSIONS)?;
            self.has_keyboard(Text::Search)?;
            strike(&show)?;
            let again = self.control_with_keyboard()?;
            if again.id != first.id {
                return Err(format!("coming back to a form gave \"{}\"", again.name));
            }
            strike(&[VK_ESCAPE])?;
            self.gone(main, Text::Save)?;
            if create == Text::NewJob {
                self.whole_job(main, form)?;
            }
        }
        strike(&SESSIONS)?;
        strike(&[VK_ESCAPE])
    }

    /// Goes round the theme editor.
    ///
    /// # Arguments
    /// * `settings` - The Settings window.
    ///
    /// # Errors
    /// Returns an error when it does not open or Tab does not go round.
    pub fn theme_editor(&self, settings: Shown) -> XResult<()> {
        self.press(settings, Text::NewTheme)?;
        self.control(settings, Text::Cancel)?;
        self.picture("theme-editor", settings)?;
        self.walk(settings, &[], None)?;
        self.press(settings, Text::Cancel)?;
        self.gone(settings, Text::Cancel)
    }

    /// Asks to reset every shortcut, keeps to the dialog, leaves it with the keyboard and then says yes.
    ///
    /// # Arguments
    /// * `settings` - The Settings window, on the Keyboard section.
    ///
    /// # Errors
    /// Returns an error when the keyboard is lost.
    pub fn reset_shortcuts(&self, settings: Shown) -> XResult<()> {
        let buttons = [Text::Cancel, Text::ResetAllShortcutsConfirm];
        for button in buttons {
            self.press(settings, Text::ResetAllShortcuts)?;
            self.control(settings, Text::Cancel)?;
            self.stays_among(buttons)?;
            while self.next_stop()?.name != self.say(button) {}
            self.picture(&format!("reset-{button:?}"), settings)?;
            strike(&[VK_RETURN])?;
            self.gone(settings, Text::Cancel)?;
            self.next_stop()?;
        }
        Ok(())
    }
}
