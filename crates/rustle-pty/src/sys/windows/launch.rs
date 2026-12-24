use std::collections::BTreeMap;
use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED, HANDLE,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
};

use super::host::PseudoConsole;
use super::job::Job;
use super::{ENDED_BY_RUSTLE, owned};

const MAX_ATTRIBUTES: u32 = 3;
const COMMAND_PROMPT: &str = "cmd";
const PROGRAM_EXTENSIONS: [&str; 2] = ["exe", "com"];
const PATH_VARIABLE: &str = "PATH";
const VERBATIM: &str = r"\\?\";
const SKIPS_OWN_FOLDER: &str = "NoDefaultCurrentDirectoryInExePath";

pub struct Launch<'a> {
    pub program: &'a Path,
    pub args: &'a [String],
    pub folder: &'a Path,
    pub environment: &'a [u16],
    pub streams: Option<[HANDLE; 3]>,
    pub flags: u32,
}

pub struct Attributes<'a> {
    pub console: Option<&'a PseudoConsole>,
    pub job: Option<&'a Job>,
    pub handles: &'a [HANDLE],
}

pub struct Started {
    pub process: OwnedHandle,
    pub pid: u32,
}

struct AttributeList(Vec<usize>);

impl Launch<'_> {
    /// Starts the program inside its job, if it has one, whether or not Windows accepts the job at creation.
    ///
    /// # Arguments
    /// * `attributes` - The console, the job and the handles it gets.
    ///
    /// # Returns
    /// The running program.
    ///
    /// # Errors
    /// Returns the Windows error.
    pub fn start(&self, attributes: &Attributes<'_>) -> io::Result<Started> {
        match self.create(attributes, true) {
            Err(error) if attributes.job.is_some() && refuses_job(&error) => {
                self.create(attributes, false)
            }
            result => result,
        }
    }

    /// Creates the process with the job as an attribute, or suspended until it is put there.
    ///
    /// # Arguments
    /// * `attributes` - The console, the job and the handles it gets.
    /// * `job_first` - Whether the process is created inside the job.
    ///
    /// # Returns
    /// The running program.
    ///
    /// # Errors
    /// Returns the Windows error; no process is left then.
    fn create(&self, attributes: &Attributes<'_>, job_first: bool) -> io::Result<Started> {
        let (at_creation, afterwards) = if job_first {
            (attributes.job.map(|job| [job.raw()]), None)
        } else {
            (None, attributes.job)
        };
        let mut list = AttributeList::new()?;
        if let Some(console) = attributes.console {
            list.set(
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                console.raw() as *const c_void,
                size_of_val(&console.raw()),
            )?;
        }
        if let Some(job) = &at_creation {
            list.set(
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                job.as_ptr().cast(),
                size_of_val(job),
            )?;
        }
        if !attributes.handles.is_empty() {
            list.set(
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                attributes.handles.as_ptr().cast(),
                size_of_val(attributes.handles),
            )?;
        }
        let mut startup = unsafe { std::mem::zeroed::<STARTUPINFOEXW>() };
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        if let Some([input, output, errors]) = self.streams {
            startup.StartupInfo.hStdInput = input;
            startup.StartupInfo.hStdOutput = output;
            startup.StartupInfo.hStdError = errors;
        }
        startup.lpAttributeList = list.pointer();
        let suspended = afterwards.map_or(0, |_| CREATE_SUSPENDED);
        let mut created = unsafe { std::mem::zeroed::<PROCESS_INFORMATION>() };
        let mut command = wide(command_line(self.program, self.args)?);
        let done = unsafe {
            CreateProcessW(
                wide(self.program).as_ptr(),
                command.as_mut_ptr(),
                ptr::null(),
                ptr::null(),
                i32::from(!attributes.handles.is_empty()),
                self.flags | suspended | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                self.environment.as_ptr().cast(),
                wide(plain_folder(self.folder)).as_ptr(),
                &startup.StartupInfo,
                &mut created,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        let started = Started {
            process: owned(created.hProcess)?,
            pid: created.dwProcessId,
        };
        let thread = owned(created.hThread)?;
        if let Some(job) = afterwards {
            if let Err(error) = job.adopt(&started.process) {
                let process = started.process.as_raw_handle();
                unsafe { TerminateProcess(process, ENDED_BY_RUSTLE) };
                return Err(error);
            }
            unsafe { ResumeThread(thread.as_raw_handle()) };
        }
        Ok(started)
    }
}

impl AttributeList {
    /// Makes room for the attributes a program can get.
    ///
    /// # Returns
    /// An empty list.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn new() -> io::Result<Self> {
        let mut bytes = 0;
        unsafe {
            InitializeProcThreadAttributeList(ptr::null_mut(), MAX_ATTRIBUTES, 0, &mut bytes)
        };
        let mut list = Self(vec![0; bytes.div_ceil(size_of::<usize>())]);
        let made = unsafe {
            InitializeProcThreadAttributeList(list.pointer(), MAX_ATTRIBUTES, 0, &mut bytes)
        };
        if made == 0 {
            list.0.clear();
            return Err(io::Error::last_os_error());
        }
        Ok(list)
    }

    /// Adds one attribute.
    ///
    /// # Arguments
    /// * `attribute` - Which one.
    /// * `value` - Its value, which must stay in place until the program is created.
    /// * `size` - The value's size in bytes.
    ///
    /// # Errors
    /// Returns the Windows error.
    fn set(&mut self, attribute: u32, value: *const c_void, size: usize) -> io::Result<()> {
        let set = unsafe {
            UpdateProcThreadAttribute(
                self.pointer(),
                0,
                attribute as usize,
                value,
                size,
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Gives the list in the form Windows calls take.
    ///
    /// # Returns
    /// The start of the list.
    fn pointer(&mut self) -> *mut c_void {
        self.0.as_mut_ptr().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            unsafe { DeleteProcThreadAttributeList(self.pointer()) };
        }
    }
}

/// Tells whether a failed start may be Windows refusing the job for a Store program.
///
/// # Arguments
/// * `error` - The error.
///
/// # Returns
/// True when starting suspended is worth a try.
fn refuses_job(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error().map(i32::cast_unsigned),
        Some(ERROR_ACCESS_DENIED | ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED)
    )
}

/// Converts text to the NUL-terminated UTF-16 that Windows calls take.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// The code units with a final zero.
pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Drops the prefix that programs do not accept in their starting folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// `C:\x` for `\\?\C:\x`, else the folder as it is.
fn plain_folder(folder: &Path) -> &Path {
    folder
        .to_str()
        .and_then(|text| text.strip_prefix(VERBATIM))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .map_or(folder, Path::new)
}

/// Reads the variables Rustle itself was started with.
///
/// # Returns
/// Names and values, text that is not Unicode replaced; without the one that keeps cmd from running what is in its folder, which only concerns whoever started Rustle.
pub fn own_environment() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter(|(name, _)| !name.eq_ignore_ascii_case(SKIPS_OWN_FOLDER))
        .map(|(name, value)| {
            (
                name.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

/// Builds the environment of a program; names differ only by more than their case.
///
/// # Arguments
/// * `inherited` - The variables to start from.
/// * `removed` - Names to leave out of those.
/// * `added` - Variables to set, the last one of a name winning.
///
/// # Returns
/// The entries sorted by name, each ended by a zero, and a final zero.
///
/// # Errors
/// Returns `InvalidInput` for a name or value Windows cannot hold.
pub fn environment_block(
    inherited: &[(String, String)],
    removed: &[String],
    added: &[(String, String)],
) -> io::Result<Vec<u16>> {
    let mut variables: BTreeMap<String, (&str, &str)> = inherited
        .iter()
        .map(|(name, value)| (name.to_uppercase(), (name.as_str(), value.as_str())))
        .collect();
    for name in removed {
        variables.remove(&name.to_uppercase());
    }
    for (name, value) in added {
        variables.insert(name.to_uppercase(), (name, value));
    }
    let mut block = Vec::new();
    for (name, value) in variables.values() {
        let named = !name.is_empty() && !name.chars().skip(1).any(|letter| letter == '=');
        if !named || name.contains('\0') || value.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("the variable `{name}` cannot be passed on"),
            ));
        }
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

/// Finds a program by path or, for a bare name, in the folders of the search path only.
///
/// # Arguments
/// * `program` - The path or name.
/// * `folder` - What a relative path starts from.
/// * `inherited` - The variables the program inherits.
/// * `added` - Variables set on top of them.
///
/// # Returns
/// The program's full path.
///
/// # Errors
/// Returns `NotFound` when there is no such program.
pub fn find_program(
    program: &Path,
    folder: &Path,
    inherited: &[(String, String)],
    added: &[(String, String)],
) -> io::Result<PathBuf> {
    if program.is_absolute() {
        return Ok(program.to_path_buf());
    }
    if program.components().count() > 1 {
        return Ok(folder.join(program));
    }
    let search = added
        .iter()
        .chain(inherited)
        .find(|(name, _)| name.eq_ignore_ascii_case(PATH_VARIABLE))
        .map_or("", |(_, value)| value.as_str());
    let complete = program.extension().is_some_and(|extension| {
        PROGRAM_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    let file = if complete {
        program.to_path_buf()
    } else {
        program.with_added_extension(PROGRAM_EXTENSIONS[0])
    };
    std::env::split_paths(search)
        .filter(|place| place.is_absolute())
        .map(|place| place.join(&file))
        .find(|path| path.is_file())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("`{}` was not found", program.display()),
            )
        })
}

/// Builds the one command line a Windows program gets.
///
/// # Arguments
/// * `program` - The program.
/// * `args` - Its arguments; Command Prompt reads its line by its own rules, so it gets them as they are.
///
/// # Returns
/// The line, with the program first.
///
/// # Errors
/// Returns `InvalidInput` for an argument with a NUL.
fn command_line(program: &Path, args: &[String]) -> io::Result<String> {
    if args.iter().any(|arg| arg.contains('\0')) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let verbatim = program
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case(COMMAND_PROMPT));
    let mut line = format!("\"{}\"", program.display());
    for arg in args {
        line.push(' ');
        if verbatim {
            line.push_str(arg);
        } else {
            quote(arg, &mut line);
        }
    }
    Ok(line)
}

/// Adds an argument so that the program's own splitter gives it back unchanged.
///
/// # Arguments
/// * `arg` - The argument.
/// * `line` - The command line to extend.
fn quote(arg: &str, line: &mut String) {
    let plain = !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']);
    if plain {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0;
    for letter in arg.chars() {
        match letter {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes + 1));
                backslashes = 0;
            }
            _ => backslashes = 0,
        }
        line.push(letter);
    }
    line.extend(std::iter::repeat_n('\\', backslashes));
    line.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Threading::{
        CREATE_NO_WINDOW, GetExitCodeProcess, INFINITE, WaitForSingleObject,
    };

    fn pair(name: &str, value: &str) -> (String, String) {
        (name.to_string(), value.to_string())
    }

    fn entries(block: &[u16]) -> Vec<String> {
        assert!(block.ends_with(&[0, 0]));
        block
            .split(|unit| *unit == 0)
            .filter(|entry| !entry.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    #[test]
    fn variables_merge_without_case_and_come_sorted() {
        let inherited = [
            pair("=C:", r"C:\work"),
            pair("Path", "old"),
            pair("SECRET", "x"),
            pair("Zeta", "1"),
        ];
        let removed = ["secret".to_string()];
        let added = [pair("PATH", "new"), pair("Ñandú", "🚀"), pair("Empty", "")];
        let block = environment_block(&inherited, &removed, &added).unwrap();
        assert_eq!(
            entries(&block),
            [r"=C:=C:\work", "Empty=", "PATH=new", "Zeta=1", "Ñandú=🚀"]
        );
        assert_eq!(environment_block(&[], &[], &[]).unwrap(), [0, 0]);
        for bad in [pair("", "x"), pair("A=B", "x"), pair("A", "x\0y")] {
            assert!(environment_block(&[], &[], &[bad]).is_err());
        }
    }

    #[test]
    fn arguments_keep_their_text_and_cmd_gets_its_line_untouched() {
        let line = |program: &str, args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
            command_line(Path::new(program), &args).unwrap()
        };
        assert_eq!(
            line(
                r"C:\a b\x.exe",
                &["", "plain", "two words", r#"say "hi""#, r"end\", r"dir \"]
            ),
            r#""C:\a b\x.exe" "" plain "two words" "say \"hi\"" end\ "dir \\""#
        );
        assert_eq!(
            line(
                r"C:\Windows\System32\cmd.exe",
                &["/s", "/c", r#""echo "a b"""#]
            ),
            r#""C:\Windows\System32\cmd.exe" /s /c "echo "a b"""#
        );
        assert!(command_line(Path::new("x"), &["a\0b".to_string()]).is_err());
    }

    #[test]
    fn a_bare_name_is_searched_in_the_path_and_nowhere_else() {
        let folder = std::env::temp_dir().join(format!("rustle-find-{}", std::process::id()));
        let tools = folder.join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(folder.join("here.exe"), "").unwrap();
        std::fs::write(tools.join("tool.exe"), "").unwrap();
        std::fs::write(tools.join("python3.12.exe"), "").unwrap();
        let path = [pair("Path", &format!(".;{}", tools.display()))];
        let find = |name: &str| find_program(Path::new(name), &folder, &path, &[]);
        assert_eq!(find("tool").unwrap(), tools.join("tool.exe"));
        assert_eq!(find("tool.exe").unwrap(), tools.join("tool.exe"));
        assert_eq!(find("python3.12").unwrap(), tools.join("python3.12.exe"));
        assert_eq!(find("here").unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(
            find(r"tools\tool.exe").unwrap(),
            folder.join(r"tools\tool.exe")
        );
        assert_eq!(
            find_program(Path::new("tool"), &folder, &path, &[pair("PATH", "")])
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_program_that_refuses_the_job_at_creation_is_put_there_before_it_runs() {
        let job = Job::create(true).unwrap();
        let environment = environment_block(&own_environment(), &[], &[]).unwrap();
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        let args = ["/d", "/c", "exit 4"].map(str::to_string);
        let started = Launch {
            program: &system.join("cmd.exe"),
            args: &args,
            folder: &system,
            environment: &environment,
            streams: None,
            flags: CREATE_NO_WINDOW,
        }
        .create(
            &Attributes {
                console: None,
                job: Some(&job),
                handles: &[],
            },
            false,
        )
        .unwrap();
        assert!(job.contains(started.pid));
        let mut code = 0;
        unsafe {
            WaitForSingleObject(started.process.as_raw_handle(), INFINITE);
            GetExitCodeProcess(started.process.as_raw_handle(), &mut code);
        }
        assert_eq!(code, 4);
        assert!(refuses_job(&io::Error::from_raw_os_error(5)));
        assert!(!refuses_job(&io::Error::from_raw_os_error(2)));
    }

    #[test]
    fn starting_folders_lose_the_verbatim_prefix() {
        assert_eq!(plain_folder(Path::new(r"\\?\C:\x")), Path::new(r"C:\x"));
        for kept in [r"C:\x", r"\\server\share", r"\\?\UNC\server\share"] {
            assert_eq!(plain_folder(Path::new(kept)), Path::new(kept));
        }
    }
}
