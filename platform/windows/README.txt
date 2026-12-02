twig @VERSION@ for Windows

A git GUI that keeps every tracked repo and its worktrees on the left and
the selected one on the right. Needs Windows 10 or 11 (64-bit) and git on
PATH (https://git-scm.com).

Getting started
---------------
1. Run twig-@VERSION@-windows-x64-setup.exe. It asks whether to install for
   you only (into %LOCALAPPDATA%\Programs\twig, no administrator rights) or
   for all users (into Program Files).
2. Start twig from the Start menu.
3. Drop a repo on the window to add it, or drop a folder to add every repo
   in it. Folders on the command line are added the same way:
   twig.exe D:\code

The repo list is saved in %APPDATA%\twig\library.json.

The builds are not code-signed, so SmartScreen warns the first time you
run the installer. Choose "More info", then "Run anyway", if you trust
where the download came from.
