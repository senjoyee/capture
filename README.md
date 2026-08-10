# Capture — setting it up on a new Windows machine

Capture is a small program that sits in the corner of your screen. You hold a key, you talk,
and what you said appears as text wherever you were already typing.

This page is the whole set-up, start to finish. Follow it in order. Do not skip a step
because it looks obvious — step 1 is the one people miss, and nothing after it works without
it.

**Before you start you need three things:**

1. A Windows 11 machine.
2. About twenty minutes, most of which is waiting for downloads.
3. The Azure key. This is a long line of letters and numbers. It is a password: do not email
   it to yourself, do not paste it into a chat window. If you do not have it, you cannot
   finish this — get it from whoever set up the Azure account.

---

## Step 1 — Install the tools that build the program

Capture is not a download. You build it on the machine you are going to use it on. That needs
two things installed, and they must both be there.

### 1a. The C++ build tools

Go to <https://visualstudio.microsoft.com/visual-studio-build-tools/> and download **Build
Tools for Visual Studio**.

Run it. It shows a grid of tick boxes. Tick the one called **Desktop development with C++**.
Ignore everything else. Click Install and let it finish.

> **Why this matters.** This is the part that glues the finished program together. Without it
> the build gets almost to the end and then stops with a message about a "linker". People
> usually blame Rust for that. It is this.

### 1b. Rust

Go to <https://rustup.rs> and download `rustup-init.exe`. Run it.

It opens a black window and asks a question. Press **1** and Enter to accept the default.
Wait for it to finish, then **close every command window you have open.** They will not know
Rust exists until you open a new one.

### 1c. Check both worked

Open a new command window: press the Windows key, type `cmd`, press Enter. Then type:

```bash
cargo --version
```

You should get a line with a version number in it. If instead it says the command is not
recognised, Rust is not installed properly — go back to 1b.

---

## Step 2 — Get the code onto this machine

Copy the whole `capture` folder across, however you like — a USB stick, OneDrive, or by
cloning it if it is on GitHub.

**One thing to know:** there is a folder inside called `target`. It is huge, it is entirely
rebuilt by step 3, and you do not need to copy it. Leaving it out will save you several
gigabytes.

There is also a file called `.env` on the old machine, if you made one. **Do not copy it.**
It may hold the key in plain text, and step 4 stores the key properly instead.

---

## Step 3 — Build it

In your command window, go to the folder you just copied and build:

```bash
cd C:\GenAI\capture
```

```bash
cargo build --release
```

The first build takes a few minutes and prints a great deal of text. That is normal. You want
the last line to say **`Finished`**. If it says `error`, stop here — the message will name
what is missing, and it is almost always step 1a.

When it finishes there is a new file: `target\release\capture.exe`. That is the program.

---

## Step 4 — Give it the key

```bash
target\release\capture.exe --set-key
```

It asks you to paste the key. Paste it and press Enter. **Nothing appears on screen while you
paste.** That is deliberate, not a fault — it stops the key being left behind in the window's
history where anyone scrolling up could read it.

The key is then stored by Windows itself, in the same place Windows keeps saved passwords. You
can see it, and delete it, in Control Panel → Credential Manager. It is not written into any
file in this folder.

You only do this once per machine. The key does not travel with the code, so a new machine
always needs this step.

---

## Step 5 — Let it hear you

Windows blocks the microphone for programs like this by default, and when it is blocked
Capture looks broken rather than blocked.

1. Press the Windows key, type `microphone privacy`, press Enter.
2. Turn on **Microphone access**.
3. Scroll down and turn on **Let desktop apps access your microphone**.

---

## Step 6 — Check it is set up

```bash
target\release\capture.exe --status
```

Two lines come back. The first should say the key is stored, and give a number of characters.
The second will say startup is off — that is expected, it is the next step.

If the first line says NOT SET, the paste in step 4 did not take. Do step 4 again.

---

## Step 7 — Make it start when you log in

```bash
target\release\capture.exe --install-startup
```

Run `--status` once more. Both lines should now be positive.

> **A trap worth knowing about.** This remembers the exact location of `capture.exe`, and that
> location is inside the `target` folder. If you ever delete that folder, or move the project,
> Capture will silently stop starting at login. It does not warn you. If that happens, build
> again and run `--install-startup` again.

You can turn this off at any time in Task Manager → Startup apps, or by running
`--uninstall-startup`.

---

## Using it

Run `target\release\capture.exe`, or just log out and back in if you did step 7.

A blue microphone appears in the notification area, in the bottom-right corner of the screen
next to the clock. That icon *is* the program — there is no window.

1. Click into whatever you want the text to land in. A document, a browser box, anything.
2. Hold **Ctrl+Shift+W** and speak.
3. Let go. The text appears where your cursor was.

Three things worth knowing:

- **Double-tap** the key instead of holding it and it stays on, hands free. Press it again to
  stop.
- **Escape**, while you are still holding the key, throws the recording away.
- **Right-click the microphone icon** for Pause and Quit. Pause it before you type a password.
  While paused the icon turns grey.

A black command window also stays open while it runs. It prints how long each piece took. That
is for development and it will go away in a later version.

---

## When something is wrong

| What you see | What it usually is |
|---|---|
| Nothing happens when you hold the key | Capture is not running, or it is paused. Look for the icon. |
| It runs but hears silence | Step 5 was skipped. |
| It stopped starting at login | The `target` folder was deleted or moved. See step 7. |
| An error about the key when you speak | The key is wrong or expired. Run `--set-key` again. |
| It no longer appears at login after a rebuild | Same as above. Re-run `--install-startup`. |

To see every command the program takes:

```bash
target\release\capture.exe --help
```

**That list, and `--status`, are the truth.** This page can go out of date; those cannot,
because they come from the program itself.

---

## If you are not the original owner

This guide assumes you are the same person, on a second machine, using the same Azure account.

If you are someone else, or you have your own Azure account, there is one extra step before
step 3: the address of the Azure account is written into the source code, in
`crates/capture-core/src/stt/models.rs`. It has to be changed to yours, along with the names
of the deployments you have created there. That file is the only place in the whole project
where any of that is written down, deliberately, so it is the only file you need to touch.

---

## For anyone changing the icon

The microphone icons are generated, not hand-drawn, by
`crates/capture-app/assets/make-icons.ps1`. Edit the numbers at the top of that script and run
it to change the shape or the colours:

```bash
powershell -ExecutionPolicy Bypass -File crates\capture-app\assets\make-icons.ps1
```

It writes the two icon files and a `preview.png` showing them at real size against both a
light and a dark taskbar. Rebuild afterwards for the change to reach the program.
