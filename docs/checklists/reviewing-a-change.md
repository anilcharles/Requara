# Reviewing a change

These checks need judgment, so no automated check replaces them. Go through the parts that fit the
change, in addition to [Testing before a merge](testing.md).

## 1. App screens

Open each changed screen and look at it, in the web app and in the desktop app:

- in light and dark, in a wide and a narrow window, and on a phone for the web app;
- with long names and values, and with many rows;
- empty, while loading, after a failure, and as a viewer who may not edit.

Nothing should be cut off, overlap or stay empty without saying why.

## 2. Keyboard and screen reader

- Every action can be reached and used with the keyboard, in a sensible Tab order.
- An open dialog takes the focus and keeps it. Escape closes the topmost dialog or menu.
- Every control has a name that a screen reader can say, and the focused control is visible.

## 3. Data safety

Ask whether the change can lose or mix up an edit, a secret or an attached file:

- when two people, or two tabs, change the same thing;
- when something is moved, copied, imported, exported or restored;
- when saving fails halfway, or the page or app closes with unsaved edits.

If something can't be carried over, the app says what was left out.

## 4. Security and limits

- What leaves the server or the computer, and to whom? Secret values stay out of logs, history,
  exports and messages to an AI provider.
- Does the server itself check that the person may do this, and not only the screen?
- What can a hostile file, address or answer do? Input has a limit on size, and waiting has a limit
  on time.

Report a security problem that is already released privately to the maintainer, not in a public
issue or pull request.

## 5. False success

Make the action fail on purpose: stop the server, use a wrong key, delete what it depends on. A
failed run, test, save or monitor must not look as if it passed.

## 6. Merge conflicts

After resolving a conflict, compare the branch with main (`git diff origin/main...HEAD` and
`git diff origin/main`). Only your own change should show. Anything else means that the merge undid
someone's work.

## 7. What was not checked

Say it in the pull request, in plain words. Typical examples are the installed macOS or Windows app,
a real cloud account for secret or file storage, and a file exported by the real version of another
tool.
