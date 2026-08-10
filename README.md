# Capture: setting it up on a new Windows machine

Capture is a small program that sits in the corner of your screen. You hold a key, you talk,
and what you said appears as text wherever you were already typing.

**Before you start you need three things:**

1. A Windows 11 machine.
2. About twenty minutes, most of which is waiting for downloads.
3. The Azure key. This is a long line of letters and numbers. It is a password: do not email
   it to yourself, do not paste it into a chat window. If you do not have it, you cannot
   finish this. Get it from whoever set up the Azure account.

---

# The quick way: run the setup script

Three commands, then the script does the rest and tells you what it is doing.

**1.** Install Git from <https://git-scm.com/download/win>. Click Next on every question.

**2.** Open a new command window and fetch the code:

```bash
git clone https://github.com/senjoyee/capture.git C:\GenAI\capture
```

**3.** Now open PowerShell **as an administrator**. This matters: press the Windows key, type
`powershell`, right-click **Windows PowerShell** and choose **Run as administrator**. Then:

```bash
cd C:\GenAI\capture
```

```bash
powershell -ExecutionPolicy Bypass -File setup.ps1
```

From there it installs the build tools and Rust, builds Capture, asks you to paste your key,
opens the microphone setting for you, and offers to start Capture when you log in. It checks
every step before moving to the next, and if something is wrong it stops and tells you what to
do about it in plain words.

**It asks you for exactly two things:** your key, and one click in Windows Settings.

Want to see what it would do without changing anything?

```bash
powershell -ExecutionPolicy Bypass -File setup.ps1 -CheckOnly
```

That inspects the machine, reports what is missing, and installs nothing. It does not need
administrator rights.

Once it finishes, skip to **[Using it](#using-it)** near the bottom of this page.

---

# Doing it by hand

Everything below is the same set-up done manually. You do not need it if the script worked.
It is here for when the script cannot run, or when you want to know what it is doing.

Follow it in order. Do not skip a step because it looks obvious. Step 1 is the one people
miss, and nothing after it works without it.

---

## Step 1: Install the tools that build the program

Capture is not a download. You build it on the machine you are going to use it on. That needs
three things installed, and all three have to be there.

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

### 1c. Git

This is how you fetch the code in step 2. Go to <https://git-scm.com/download/win>, download
it, and run it. It asks a long series of questions. Click Next on every one. The defaults are
fine.

### 1d. Check they worked

Open a new command window: press the Windows key, type `cmd`, press Enter. Then type these two
lines, one at a time:

```bash
cargo --version
```

```bash
git --version
```

Each should print a version number. If either says the command is not recognised, that one did
not install, so go back and do it again. **Use a command window you opened *after* installing**,
or it will not know they exist.

---

## Step 2: Get the code onto this machine

The code lives in a **private** repository. Only your own GitHub account can see it, so the
first command will ask you to sign in. Follow whatever it puts on screen.

```bash
git clone https://github.com/senjoyee/capture.git C:\GenAI\capture
```

That creates the folder and fills it. Everything from here on assumes `C:\GenAI\capture`; if
you put it somewhere else, use that path instead.

> **Do not copy the old machine's folder across by hand instead.** Two things there are traps.
> A folder called `target` is several gigabytes of rebuilt-anyway output. And a file called
> `.env`, if one exists, may hold the key as plain text. Step 4 stores it properly instead.
> Cloning gets you neither, which is the point.

---

## Step 3: Build it

In your command window, go into the folder you just cloned and build:

```bash
cd C:\GenAI\capture
```

```bash
cargo build --release
```

The first build takes a few minutes and prints a great deal of text. That is normal. You want
the last line to say **`Finished`**. If it says `error`, stop here. The message will name
what is missing, and it is almost always step 1a.

When it finishes there is a new file: `target\release\capture.exe`. That is the program.

---

## Step 4: Give it the key

```bash
target\release\capture.exe --set-key
```

It asks you to paste the key. Paste it and press Enter. **Nothing appears on screen while you
paste.** That is deliberate, not a fault. It stops the key being left behind in the window's
history where anyone scrolling up could read it.

The key is then stored by Windows itself, in the same place Windows keeps saved passwords. You
can see it, and delete it, in Control Panel → Credential Manager. It is not written into any
file in this folder.

You only do this once per machine. The key does not travel with the code, so a new machine
always needs this step.

---

## Step 5: Let it hear you

Windows blocks the microphone for programs like this by default, and when it is blocked
Capture looks broken rather than blocked.

1. Press the Windows key, type `microphone privacy`, press Enter.
2. Turn on **Microphone access**.
3. Scroll down and turn on **Let desktop apps access your microphone**.

---

## Step 6: Check it is set up

```bash
target\release\capture.exe --status
```

Two lines come back. The first should say the key is stored, and give a number of characters.
The second will say startup is off, which is expected. It is the next step.

If the first line says NOT SET, the paste in step 4 did not take. Do step 4 again.

---

## Step 7: Make it start when you log in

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
next to the clock. That icon *is* the program. There is no window.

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
