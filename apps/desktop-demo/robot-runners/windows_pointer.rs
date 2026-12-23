// The pointer of Windows for the robots, moved through PowerShell: a press goes
// through the window procedure of the app like the one of a mouse.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use cranpose::Robot;

use crate::output_paths::diagnostic_path;

// Reads one command a line and answers each with a line.
const SCRIPT: &str = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Desk {
  [StructLayout(LayoutKind.Sequential)] public struct Spot { public int X; public int Y; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string kind, string title);
  [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr window, ref Spot spot);
  [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern void mouse_event(uint flags, int x, int y, uint data, UIntPtr extra);
  public static string Move(string title, int x, int y) {
    var window = FindWindow(null, title);
    if (window == IntPtr.Zero) return "no window " + title;
    var spot = new Spot { X = x, Y = y };
    ClientToScreen(window, ref spot);
    SetCursorPos(spot.X, spot.Y);
    mouse_event(1, 0, 0, 0, UIntPtr.Zero);
    return "ok";
  }
  public static string Button(uint flag) { mouse_event(flag, 0, 0, 0, UIntPtr.Zero); return "ok"; }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, System.Text.StringBuilder title, int size);
  public static string FrontTitle() {
    var title = new System.Text.StringBuilder(256);
    GetWindowText(GetForegroundWindow(), title, title.Capacity);
    return title.ToString();
  }
  public static string Front(IntPtr window) {
    SetForegroundWindow(window);
    return GetForegroundWindow() == window ? "ok" : "the other program stayed in the background";
  }
}
'@
while ($null -ne ($line = [Console]::In.ReadLine())) {
  $word, $rest = $line.Split(' ', 2)
  $answer = switch ($word) {
    'move' { $x, $y, $title = $rest.Split(' ', 3); [Desk]::Move($title, [int]$x, [int]$y) }
    'press' { [Desk]::Button(2) }
    'release' { [Desk]::Button(4) }
    'front' { [Desk]::FrontTitle() }
    'steal' {
      $form = New-Object System.Windows.Forms.Form
      $form.Text = 'Another Program'; $form.TopMost = $true; $form.WindowState = 'Maximized'
      $form.Show(); [System.Windows.Forms.Application]::DoEvents()
      [Desk]::Front($form.Handle)
    }
  }
  [System.Windows.Forms.Application]::DoEvents()
  [Console]::Out.WriteLine($answer)
}
"#;

pub(crate) struct SystemPointer {
    window: &'static str,
    script: Child,
    input: ChildStdin,
    answers: BufReader<ChildStdout>,
}

impl SystemPointer {
    pub(crate) fn over(window: &'static str) -> Self {
        let path = diagnostic_path(&format!("pointer-{}.ps1", std::process::id()));
        std::fs::write(&path, SCRIPT).expect("the pointer script is written");
        let mut script = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("PowerShell starts");
        Self {
            window,
            input: script.stdin.take().expect("the script reads commands"),
            answers: BufReader::new(script.stdout.take().expect("the script answers")),
            script,
        }
    }

    pub(crate) fn move_to(&mut self, _robot: &Robot, x: f32, y: f32) {
        self.run(&format!("move {x} {y} {}", self.window));
    }

    pub(crate) fn press(&mut self, _robot: &Robot) {
        self.run("press");
    }

    pub(crate) fn release(&mut self, _robot: &Robot) {
        self.run("release");
    }

    // Opens a window of another program and gives it the pointer.
    pub(crate) fn give_to_another_program(&mut self) {
        self.run("steal");
    }

    pub(crate) fn window_with_the_focus(&mut self) -> String {
        self.ask("front")
    }

    fn run(&mut self, command: &str) {
        assert_eq!(self.ask(command), "ok", "{command}");
    }

    fn ask(&mut self, command: &str) -> String {
        writeln!(self.input, "{command}").expect("the script takes a command");
        let mut answer = String::new();
        self.answers
            .read_line(&mut answer)
            .expect("the script answers");
        answer.trim().to_owned()
    }
}

impl Drop for SystemPointer {
    fn drop(&mut self) {
        let _ = self.script.kill();
    }
}
