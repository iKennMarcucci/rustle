@echo off
setlocal enableextensions
cd /d "%~dp0"
if not defined TESTED_GIT set "TESTED_GIT=%ProgramFiles%\Git"
if not defined TESTED_ROUNDS set "TESTED_ROUNDS=1000"
if not exist "%TESTED_GIT%\bin\bash.exe" (
  echo Git Bash is not in "%TESTED_GIT%"
  exit /b 2
)
if exist temp rmdir /s /q temp
if exist logs rmdir /s /q logs
mkdir temp
mkdir logs
set "TEMP=%CD%\temp"
set "TMP=%CD%\temp"
set "ROUNDS=terminal::ahead::tests::windows_tests::rounds"
"%TESTED_GIT%\usr\bin\uname.exe" -r > logs\runtime.txt
set /p RUNTIME=< logs\runtime.txt
call :say "Git Bash with runtime %RUNTIME%, started at %TIME%"
for %%c in (before after) do (
  call :shape %%c a_line_typed_right_after_ctrl_c_runs_whole ctrl-c
  call :shape %%c a_line_typed_behind_another_runs_with_its_letters_in_order order
  call :shape %%c the_prompt_comes_back_when_the_size_changes_right_after_a_line size
)
call :rule "a line typed after Ctrl+Z or Ctrl+\" rustle-tests.exe %ROUNDS%::a_line_typed_right_after_a_key_that_suspends_or_quits_runs_whole signals
call :rule "typed while a startup file loads" rustle-tests.exe early_tests early
call :rule "keys behind those that wait" rustle-tests.exe order_tests waiting
call :rule "an answer to a job beside a new size" rustle-tests.exe an_answer_is_not_lost job
call :rule "1,200 lines beside a change of size" git_bash.exe no_line_is_lost lines
call :rule "output while the size changes" git_bash.exe resizes_while output
set "TEMP="
rmdir /s /q temp
call :say "ended at %TIME%"
exit /b 0

:shape
"%~1\check\rustle-tests.exe" --nocapture --test-threads=1 --exact %ROUNDS%::%~2 > "logs\%~1-%~3.txt" 2>&1
set "SAID=no result, see logs\%~1-%~3.txt"
for /f "usebackq delims=" %%l in (`findstr /c:"rounds wrong" "logs\%~1-%~3.txt"`) do set "SAID=%%l"
call :say "%~1 the repair: %SAID%"
exit /b 0

:rule
"after\check\%~2" --nocapture --test-threads=2 %~3 > "logs\after-%~4.txt" 2>&1
if errorlevel 1 (set "SAID=WRONG, see logs\after-%~4.txt") else (set "SAID=right")
call :say "after the repair: %~1: %SAID%"
exit /b 0

:say
echo %~1
>> logs\results.txt echo %~1
exit /b 0
