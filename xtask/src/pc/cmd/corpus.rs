use Code::{Any, Is, Refused, Unknown};
use Output::{Anything, Has, Lines, Said};

#[derive(Clone, Copy)]
pub enum Code {
    Is(i32),
    Unknown,
    Refused,
    Any,
}

#[derive(Clone, Copy)]
pub enum Output {
    Lines(&'static str),
    Said(&'static str),
    Has(&'static str),
    Anything,
}

pub type Case = (&'static str, Code, Output);

pub const FOLDER: &str = "{here}";
pub const INTERRUPTED: i32 = -1_073_741_510;
const UNKNOWN_NAME: &str = "'nosuchcommand' is not recognized as an internal or external command,\noperable program or batch file.";
const LOUD: &str =
    "\n{here}>echo loud one\nloud one\n\n{here}>set L=1\n\n{here}>echo loud two\nloud two";

pub const FILES: [(&str, &str); 9] = [
    ("errors.bat", "@echo off\r\necho failing\r\nexit /b 7\r\n"),
    ("inner.cmd", "call loud.bat\r\ncall quiet.bat\r\n"),
    ("loops.bat", "@echo off\r\nping -t 127.0.0.1\r\n"),
    ("loud.bat", "echo loud one\r\nset L=1\r\necho loud two\r\n"),
    (
        "quiet.bat",
        "@echo off\r\necho quiet one\r\necho quiet two\r\n",
    ),
    ("sub\\words.txt", "ñandú 漢字 €\r\n"),
    ("three.txt", "one\r\ntwo\r\nthree\r\n"),
    (
        "waits.bat",
        "echo step 1\r\n@type nul>sub\\pausing\r\npause\r\n@type nul>sub\\asking\r\nset /p NAME=Your name: \r\necho hello %NAME%\r\n",
    ),
    (
        "asks.bat",
        "@set /p ANSWER=Question? \r\n@echo got %ANSWER%\r\n",
    ),
];

pub const MARKS: [Case; 3] = [
    ("echo ñandú", Is(0), Lines("ñandú")),
    ("cmd /c exit 3", Is(3), Lines("")),
    ("nosuchcommand", Is(9009), Said(UNKNOWN_NAME)),
];

pub const SHAPES: [Case; 74] = [
    ("echo hello", Is(0), Lines("hello")),
    ("echo one & echo two", Is(0), Lines("one\ntwo")),
    ("echo a && echo b", Is(0), Lines("a\nb")),
    ("echo a || echo b", Is(0), Lines("a")),
    ("cmd /c exit 3", Is(3), Lines("")),
    ("echo %errorlevel%", Unknown, Lines("3")),
    ("cmd /c exit 4", Is(4), Lines("")),
    ("if errorlevel 4 echo kept", Unknown, Lines("kept")),
    ("cmd /c exit 3 || echo failed", Is(3), Lines("failed")),
    ("cmd /c exit 0 && echo fine", Is(0), Lines("fine")),
    (
        "dir /b",
        Is(0),
        Lines(
            "asks.bat\nerrors.bat\ninner.cmd\nloops.bat\nloud.bat\nquiet.bat\nsub\nthree.txt\nwaits.bat",
        ),
    ),
    (
        "dir /b | sort /r",
        Is(0),
        Lines(
            "waits.bat\nthree.txt\nsub\nquiet.bat\nloud.bat\nloops.bat\ninner.cmd\nerrors.bat\nasks.bat",
        ),
    ),
    ("type three.txt | find \"two\"", Is(0), Lines("two")),
    ("echo text>out.txt", Is(0), Lines("")),
    ("type out.txt", Is(0), Lines("text")),
    ("echo more>>out.txt", Is(0), Lines("")),
    ("type out.txt missing.txt", Is(1), Has("more")),
    ("del out.txt", Is(0), Lines("")),
    ("if exist three.txt echo yes", Is(0), Lines("yes")),
    (
        "if exist nofile (echo yes) else (echo no)",
        Is(0),
        Lines("no"),
    ),
    ("if 1==1 echo same", Is(0), Lines("same")),
    ("for %i in (a b c) do @echo %i", Is(0), Lines("a\nb\nc")),
    (
        "for %i in (a b) do echo %i",
        Is(0),
        Lines("\n{here}>echo a\na\n\n{here}>echo b\nb"),
    ),
    ("for /l %i in (1,1,3) do @echo %i", Is(0), Lines("1\n2\n3")),
    (
        "for /f \"tokens=1\" %i in (three.txt) do @echo %i",
        Is(0),
        Lines("one\ntwo\nthree"),
    ),
    ("set X=5", Is(0), Lines("")),
    ("echo %X%", Is(0), Lines("5")),
    ("set /a 2+3", Is(0), Lines("5")),
    ("set X", Is(0), Lines("X=5")),
    ("set X=", Is(0), Lines("")),
    ("echo %X%", Is(0), Lines("%X%")),
    ("cd sub", Is(0), Lines("")),
    ("cd", Is(0), Lines("{here}\\sub")),
    ("cd ..", Is(0), Lines("")),
    ("pushd sub", Is(0), Lines("")),
    ("popd", Is(0), Lines("")),
    ("rem a comment", Is(0), Lines("")),
    ("rem a & echo b", Is(0), Lines("")),
    (":: a label", Is(0), Lines("")),
    ("echo ^& escaped", Is(0), Lines("& escaped")),
    ("echo \"quoted & text\"", Is(0), Lines("\"quoted & text\"")),
    (
        "echo unbalanced \"quote",
        Is(0),
        Lines("unbalanced \"quote"),
    ),
    ("echo 100%", Is(0), Lines("100%")),
    ("echo a^|b", Is(0), Lines("a|b")),
    ("title a new title", Is(0), Lines("")),
    ("ver", Is(0), Has("Microsoft Windows [")),
    ("@echo at", Is(0), Lines("at")),
    ("(echo in & echo parens)", Is(0), Lines("in\nparens")),
    ("(echo x) > p.txt", Is(0), Lines("")),
    ("type p.txt", Is(0), Lines("x")),
    ("echo.", Is(0), Lines("")),
    ("echo(", Is(0), Lines("")),
    ("call echo called", Is(0), Lines("called")),
    ("call quiet.bat", Is(0), Lines("quiet one\nquiet two")),
    ("quiet.bat", Is(0), Lines("quiet one\nquiet two")),
    ("loud.bat", Is(0), Lines(LOUD)),
    ("inner.cmd", Is(0), Has("{here}>call quiet.bat")),
    ("errors.bat", Is(7), Lines("failing")),
    ("echo %errorlevel%", Unknown, Lines("7")),
    ("chcp", Is(0), Has(": ")),
    ("where cmd", Is(0), Has("\\cmd.exe")),
    ("nosuchcommand", Is(9009), Said(UNKNOWN_NAME)),
    (
        "cd nosuchfolder",
        Is(1),
        Said("The system cannot find the path specified."),
    ),
    ("copy three.txt four.txt", Is(0), Has("1 ")),
    ("fc three.txt four.txt", Is(0), Has("FC: ")),
    ("findstr /n \"o\" three.txt", Is(0), Lines("1:one\n2:two")),
    ("cmd /v:on /c \"set Y=1&echo !Y!\"", Is(0), Lines("1")),
    ("echo ñandú é 漢字", Is(0), Lines("ñandú é 漢字")),
    (
        "set /a 1/0",
        Is(1_073_750_993),
        Said("Divide by zero error."),
    ),
    ("whoami /?", Is(0), Has("/GROUPS")),
    ("hostname", Is(0), Anything),
    ("echo    spaces   kept", Is(0), Lines("   spaces   kept")),
    ("vol", Is(0), Has(" C")),
    ("date /t", Is(0), Has("20")),
];

pub const CONDITIONAL: [Case; 5] = [
    ("cmd /c exit 7", Is(7), Lines("")),
    ("if exist missing.txt del missing.txt", Unknown, Lines("")),
    ("for %i in (none*) do del %i", Unknown, Lines("")),
    ("if 1==1 cmd /c exit 6", Is(6), Lines("")),
    ("ver", Is(0), Has("Microsoft Windows [")),
];

pub const REFUSED: [Case; 6] = [
    (
        "if",
        Refused,
        Said("The syntax of the command is incorrect."),
    ),
    ("| dir", Refused, Said("| was unexpected at this time.")),
    (
        "for %i in",
        Refused,
        Said("The syntax of the command is incorrect."),
    ),
    (
        "echo a & & echo b",
        Refused,
        Said("& was unexpected at this time."),
    ),
    (")", Is(0), Lines("")),
    (
        "echo after the mistakes",
        Is(0),
        Lines("after the mistakes"),
    ),
];

pub const PAGES: [Case; 6] = [
    ("chcp 850", Is(0), Has("850")),
    ("echo ñandú", Is(0), Lines("ñandú")),
    ("chcp 65001", Is(0), Has("65001")),
    ("echo ñandú 漢字 €", Is(0), Lines("ñandú 漢字 €")),
    ("type sub\\words.txt", Is(0), Lines("ñandú 漢字 €")),
    ("chcp 437", Is(0), Has("437")),
];

pub const NESTED: [Case; 5] = [
    ("cmd /d", Any, Has("Microsoft Windows [")),
    ("echo inside", Is(0), Lines("inside")),
    ("exit 5", Is(5), Lines("")),
    ("echo outside", Unknown, Lines("outside")),
    (
        "if defined NoDefaultCurrentDirectoryInExePath (echo seen) else ver | find \"Windows\"",
        Is(0),
        Has("Microsoft Windows ["),
    ),
];
