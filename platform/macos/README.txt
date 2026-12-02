twig @VERSION@ for macOS

A git GUI that keeps every tracked repo and its worktrees on the left and
the selected one on the right. Needs macOS 11 or later and git (the Xcode
command line tools have it: xcode-select --install).

Getting started
---------------
1. Drag twig.app to Applications (on the disk image, onto the Applications
   folder next to it).
2. Open it. Drop a repo on the window to add it, or drop a folder to add
   every repo in it.

The repo list is saved in ~/Library/Application Support/twig/library.json.

The builds are not signed with a Developer ID or notarized, so macOS
blocks them the first time. Try to open twig.app once, then choose "Open
Anyway" in System Settings > Privacy & Security, if you trust where the
download came from. Or, in Terminal:
  xattr -dr com.apple.quarantine /Applications/twig.app
