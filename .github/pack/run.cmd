@echo off
setlocal enableextensions
set "HERE=%~dp0"
if "%HERE:~0,2%"=="\\" goto :elsewhere
net use %~d0 > nul 2>&1 && goto :elsewhere
cd /d "%HERE%" || goto :elsewhere
if not exist after\check\rustle-tests.exe goto :elsewhere
set "LOGS=git-bash-rounds-logs"
set "WORK=git-bash-rounds-temp"
if not defined TESTED_GIT set "TESTED_GIT=%ProgramFiles%\Git"
if not defined TESTED_ROUNDS set "TESTED_ROUNDS=1000"
if not exist "%TESTED_GIT%\bin\bash.exe" (
  echo Git Bash is not in "%TESTED_GIT%"
  exit /b 2
)
if exist %WORK% rmdir /s /q %WORK%
if exist %LOGS% rmdir /s /q %LOGS%
mkdir %WORK% || goto :elsewhere
mkdir %LOGS% || goto :elsewhere
call :processes before
set "TEMP=%CD%\%WORK%"
set "TMP=%CD%\%WORK%"
set "ROUNDS=terminal::ahead::tests::windows_tests::rounds"
"%TESTED_GIT%\usr\bin\uname.exe" -r > %LOGS%\runtime.txt
set /p RUNTIME=< %LOGS%\runtime.txt
call :say "Git Bash with runtime %RUNTIME%, started at %TIME%"
for %%c in (before after) do (
  call :shape %%c a_line_typed_right_after_ctrl_c_runs_whole ctrl-c
  call :shape %%c a_line_typed_behind_another_runs_with_its_letters_in_order order
  call :shape %%c the_prompt_comes_back_when_the_size_changes_right_after_a_line size
)
call :rule "a line typed after Ctrl+Z or Ctrl+\" rustle-tests.exe %ROUNDS%::a_line_typed_right_after_a_key_that_suspends_or_quits_runs_whole signals
call :rule "a line typed after Ctrl+C without blocks" rustle-tests.exe without_blocks_a_line plain
call :rule "a line typed after a new size and Ctrl+C" conpty.exe a_line_typed_behind_ctrl_c settling
call :rule "typed while a startup file loads" rustle-tests.exe early_tests early
call :rule "keys behind those that wait" rustle-tests.exe order_tests waiting
call :rule "an answer to a job beside a new size" rustle-tests.exe an_answer_is_not_lost job
call :rule "1,200 lines beside a change of size" git_bash.exe no_line_is_lost lines
call :rule "output while the size changes" git_bash.exe resizes_while output
set "TEMP="
set "TMP="
rmdir /s /q %WORK%
ping -n 4 127.0.0.1 > nul
call :processes after
set "LEFT=nothing"
for /f "delims=" %%l in ('findstr /v /x /l /g:%LOGS%\processes-before.txt %LOGS%\processes-after.txt') do call :left "%%l"
call :say "left running: %LEFT%"
call :say "ended at %TIME%"
exit /b 0

:elsewhere
echo Unpack the zip in a new folder on a disk of this PC and start run.cmd there.
exit /b 2

:processes
> %LOGS%\processes-%~1.txt echo program number
for /f "tokens=1,2 delims=," %%a in ('tasklist /fo csv /nh ^| findstr /i "bash.exe perl.exe sleep.exe less.exe OpenConsole.exe rustle-tests.exe conpty.exe"') do >> %LOGS%\processes-%~1.txt echo %%~a %%~b
exit /b 0

:left
if "%LEFT%"=="nothing" (set "LEFT=%~1") else (set "LEFT=%LEFT%, %~1")
exit /b 0

:shape
"%~1\check\rustle-tests.exe" --nocapture --test-threads=1 --exact %ROUNDS%::%~2 > "%LOGS%\%~1-%~3.txt" 2>&1
set "SAID=no result, see %LOGS%\%~1-%~3.txt"
for /f "usebackq delims=" %%l in (`findstr /c:"rounds wrong" "%LOGS%\%~1-%~3.txt"`) do set "SAID=%%l"
call :say "%~1 the repair: %SAID%"
exit /b 0

:rule
"after\check\%~2" --nocapture --test-threads=2 %~3 > "%LOGS%\after-%~4.txt" 2>&1
if errorlevel 1 (set "SAID=WRONG, see %LOGS%\after-%~4.txt") else (set "SAID=right")
call :say "after the repair: %~1: %SAID%"
exit /b 0

:say
echo %~1
>> %LOGS%\results.txt echo %~1
exit /b 0
