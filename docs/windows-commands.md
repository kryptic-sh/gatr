# Commands on Windows

On Windows, `gatr job` and `gatr perf` find the command to run much as a shell
does.

## Finding the command

- **A bare name** (`npm`, `cargo`) is looked up in the directories of `PATH`, in
  their order, with each extension in `PATHEXT`. So `.cmd` programs such as
  `npm` and `npx` run by their bare name. The working directory is not searched,
  nor is `System32` before the rest of `PATH`.
- **A path** (`.\build.cmd`) is taken as it is, else with a `PATHEXT` extension.

A name without an extension is only tried with one added. So a script on `PATH`
that has none (`foo`) is not found, and needs its path.

## Scripts

Scripts run under the bash of Git for Windows:

- a file that starts with `#!`, by the interpreter that line names;
- another `.sh` file, as a bash script.

Give a script by its path (`./bench.sh`), or by its full name with the extension
if it is on `PATH`. `.exe`, `.com`, `.bat` and `.cmd` files are never taken for
scripts.

A bare `bash` is Git Bash too, never the one that starts WSL. `gatr` takes the
first `bash.exe` on `PATH` that is not under the Windows directory or in a
`WindowsApps` directory, else the one in the Git installation that the `git.exe`
on `PATH` belongs to. To run something in WSL, say so: `gatr job -- wsl ...`.

Without Git Bash, a script exits with 126 and `bash` with 127.

## Commands of a shell

A job runs a program, not a line of a shell. Give a cmdlet or a pipeline to the
shell that knows it:

```powershell
gatr job --size small -- pwsh -c 'Get-ChildItem | Measure-Object'
```

## Arguments

`gatr` passes arguments to Git Bash and to scripts unchanged. Three things can
go wrong:

- **Other programs of Git Bash** (`sort`, `grep`, `find` and the like, when
  `PATH` finds Git's) read their command line again, so an argument such as
  `it's` or `*.c` can arrive changed. Run them through `bash -c '...'`.
- **A line break** in an argument to a `.bat` or `.cmd` file is refused, with
  exit status 126.
- **Text that is not valid Unicode** cannot be passed to Git Bash or a script,
  and is refused with 126.

How a job's processes are held together on Windows is in
[Locking](locking.md#how-long-a-job-counts) and, for contributors, in
[Platforms](platforms.md#windows).
