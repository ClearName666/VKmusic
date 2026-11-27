using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.IO.Compression;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("VK Музыка — Установщик")]
[assembly: AssemblyDescription("Современный установщик десктопного плеера VK Музыка для Windows 10/11")]
[assembly: AssemblyCompany("VK Music Desktop")]
[assembly: AssemblyProduct("VK Музыка")]
[assembly: AssemblyVersion("__APP_VERSION__.0")]
[assembly: AssemblyFileVersion("__APP_VERSION__.0")]

namespace VKMusicInstaller
{
    internal static class Program
    {
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        public const string AppVersion = "__APP_VERSION__";
        public const string UninstallRegKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\VKMusicDesktop";
        public const string RepoUrl = "https://github.com/ClearName666/VKmusic";

        [STAThread]
        private static int Main(string[] args)
        {
            try { SetProcessDPIAware(); } catch { }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            bool silentUpdate = false;
            bool relaunch = false;
            int waitPid = 0;
            string customDir = null;

            foreach (string arg in args)
            {
                if (arg.Equals("/S", StringComparison.OrdinalIgnoreCase) || arg.Equals("--silent-update", StringComparison.OrdinalIgnoreCase))
                    silentUpdate = true;
                else if (arg.Equals("--relaunch", StringComparison.OrdinalIgnoreCase))
                    relaunch = true;
                else if (arg.StartsWith("--wait-pid=", StringComparison.OrdinalIgnoreCase))
                    int.TryParse(arg.Substring(11), out waitPid);
                else if (arg.StartsWith("--install-dir=", StringComparison.OrdinalIgnoreCase))
                    customDir = arg.Substring(14).Trim('"');
            }

            string defaultDir = GetExistingOrDefaultInstallDir();
            string targetDir = !string.IsNullOrWhiteSpace(customDir) ? customDir : defaultDir;

            if (silentUpdate)
            {
                try
                {
                    if (waitPid > 0)
                    {
                        try
                        {
                            Process oldProc = Process.GetProcessById(waitPid);
                            oldProc.WaitForExit(8000);
                        }
                        catch { }
                    }
                    InstallerCore.StopRunningApp();
                    InstallerCore.ExtractAndRegister(targetDir, false, false, null);
                    if (relaunch)
                    {
                        string exePath = Path.Combine(targetDir, "VK Music.exe");
                        if (File.Exists(exePath))
                        {
                            Process.Start(new ProcessStartInfo(exePath)
                            {
                                WorkingDirectory = targetDir,
                                UseShellExecute = true
                            });
                        }
                    }
                    return 0;
                }
                catch
                {
                    return 1;
                }
            }

            Application.Run(new ModernSetupForm(targetDir));
            return 0;
        }

        public static string GetExistingOrDefaultInstallDir()
        {
            try
            {
                using (RegistryKey k = Registry.CurrentUser.OpenSubKey(UninstallRegKey))
                {
                    if (k != null)
                    {
                        string existing = k.GetValue("InstallLocation") as string;
                        if (!string.IsNullOrWhiteSpace(existing)) return existing;
                    }
                }
            }
            catch { }
            return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "Programs", "VKMusic");
        }
    }

    internal static class InstallerCore
    {
        public static void StopRunningApp()
        {
            try
            {
                foreach (Process p in Process.GetProcessesByName("VK Music"))
                {
                    try
                    {
                        p.Kill();
                        p.WaitForExit(4000);
                    }
                    catch { }
                }
                Thread.Sleep(250);
            }
            catch { }
        }

        public static void ExtractAndRegister(string installDir, bool createDesktopShortcut, bool createStartMenuShortcut, Action<int, string> onProgress)
        {
            Directory.CreateDirectory(installDir);
            long totalExtractedBytes = 0;

            using (Stream resStream = Assembly.GetExecutingAssembly().GetManifestResourceStream("VKMusicPayload.zip"))
            {
                if (resStream == null)
                    throw new InvalidOperationException("Архив приложения не найден внутри установщика.");

                using (ZipArchive archive = new ZipArchive(resStream, ZipArchiveMode.Read))
                {
                    int total = Math.Max(1, archive.Entries.Count);
                    int done = 0;

                    foreach (ZipArchiveEntry entry in archive.Entries)
                    {
                        done++;
                        string fullPath = Path.GetFullPath(Path.Combine(installDir, entry.FullName));
                        if (!fullPath.StartsWith(Path.GetFullPath(installDir), StringComparison.OrdinalIgnoreCase))
                            continue;

                        if (string.IsNullOrEmpty(entry.Name))
                        {
                            Directory.CreateDirectory(fullPath);
                            continue;
                        }

                        string parent = Path.GetDirectoryName(fullPath);
                        if (!string.IsNullOrEmpty(parent))
                            Directory.CreateDirectory(parent);

                        using (Stream inS = entry.Open())
                        using (FileStream outS = new FileStream(fullPath, FileMode.Create, FileAccess.Write, FileShare.None))
                        {
                            inS.CopyTo(outS);
                            totalExtractedBytes += outS.Length;
                        }

                        if (onProgress != null && (done % 3 == 0 || done == total))
                        {
                            int pct = Math.Min(96, Math.Max(2, (int)Math.Round((done * 95.0) / total)));
                            onProgress(pct, "Распаковка: " + entry.Name);
                        }
                    }
                }
            }

            // Маркер установленной версии (чтобы VK Music хранил куки в %APPDATA%\VKMusicDesktop и не терял их при обновлениях)
            string installedJson = "{\n  \"version\": \"" + Program.AppVersion + "\",\n  \"channel\": \"github-release\",\n  \"updatedAt\": \"" + DateTime.UtcNow.ToString("o") + "\"\n}\n";
            File.WriteAllText(Path.Combine(installDir, "installed.json"), installedJson);

            if (onProgress != null) onProgress(98, "Регистрация в системе Windows...");

            string mainExe = Path.Combine(installDir, "VK Music.exe");
            string uninstExe = Path.Combine(installDir, "Uninstall VK Music.exe");

            using (RegistryKey key = Registry.CurrentUser.CreateSubKey(Program.UninstallRegKey))
            {
                if (key != null)
                {
                    key.SetValue("DisplayName", "VK Музыка", RegistryValueKind.String);
                    key.SetValue("DisplayVersion", Program.AppVersion, RegistryValueKind.String);
                    key.SetValue("Publisher", "VK Music Desktop", RegistryValueKind.String);
                    key.SetValue("InstallLocation", installDir, RegistryValueKind.String);
                    key.SetValue("DisplayIcon", mainExe, RegistryValueKind.String);
                    key.SetValue("UninstallString", "\"" + uninstExe + "\" --uninstall", RegistryValueKind.String);
                    key.SetValue("QuietUninstallString", "\"" + uninstExe + "\" --uninstall --silent", RegistryValueKind.String);
                    key.SetValue("URLInfoAbout", Program.RepoUrl, RegistryValueKind.String);
                    key.SetValue("EstimatedSize", (int)Math.Max(1024, totalExtractedBytes / 1024), RegistryValueKind.DWord);
                    key.SetValue("NoModify", 1, RegistryValueKind.DWord);
                    key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                }
            }

            if (createDesktopShortcut)
            {
                string deskLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "VK Музыка.lnk");
                CreateWindowsShortcut(deskLnk, mainExe, installDir, "VK Музыка — Десктопный плеер музыки и подкастов");
            }

            if (createStartMenuShortcut)
            {
                string startLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "VK Музыка.lnk");
                CreateWindowsShortcut(startLnk, mainExe, installDir, "VK Музыка — Десктопный плеер музыки и подкастов");
            }

            if (onProgress != null) onProgress(100, "Установка успешно завершена!");
        }

        private static void CreateWindowsShortcut(string shortcutPath, string targetExe, string workDir, string description)
        {
            try
            {
                Type shellType = Type.GetTypeFromProgID("WScript.Shell");
                if (shellType == null) return;
                dynamic shell = Activator.CreateInstance(shellType);
                dynamic lnk = shell.CreateShortcut(shortcutPath);
                lnk.TargetPath = targetExe;
                lnk.WorkingDirectory = workDir;
                lnk.Description = description;
                lnk.IconLocation = targetExe + ",0";
                lnk.Save();
            }
            catch { }
        }
    }

    internal sealed class ModernSetupForm : Form
    {
        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);

        [DllImport("user32.dll")]
        private static extern bool ReleaseCapture();

        [DllImport("user32.dll")]
        private static extern IntPtr SendMessage(IntPtr hWnd, int Msg, int wParam, int lParam);

        private string _installDir;
        private bool _chkDesktop = true;
        private bool _chkStartMenu = true;
        private bool _chkLaunch = true;

        private enum Step { Configure, Installing, Done }
        private Step _step = Step.Configure;
        private int _progress = 0;
        private string _statusText = "Готов к установке";

        private TextBox _pathBox;
        private Rectangle _browseRect;
        private Rectangle _chk1Rect;
        private Rectangle _chk2Rect;
        private Rectangle _chk3Rect;
        private Rectangle _primaryBtnRect;
        private Rectangle _closeBtnRect;
        private bool _hoverPrimary;
        private bool _hoverBrowse;
        private bool _hoverClose;

        public ModernSetupForm(string defaultDir)
        {
            _installDir = defaultDir;
            Text = "Установка VK Музыки v" + Program.AppVersion;
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = new Size(560, 430);
            BackColor = Color.FromArgb(10, 10, 15);
            ForeColor = Color.FromArgb(244, 244, 246);
            DoubleBuffered = true;
            Font = new Font("Segoe UI", 9.5f, FontStyle.Regular);

            try
            {
                Icon appIcon = Icon.ExtractAssociatedIcon(Assembly.GetExecutingAssembly().Location);
                if (appIcon != null) Icon = appIcon;
            }
            catch { }

            _pathBox = new TextBox
            {
                Text = _installDir,
                BorderStyle = BorderStyle.None,
                BackColor = Color.FromArgb(20, 20, 28),
                ForeColor = Color.FromArgb(232, 232, 240),
                Font = new Font("Segoe UI", 9.5f),
                Location = new Point(44, 178),
                Size = new Size(376, 20)
            };
            _pathBox.TextChanged += (s, e) => { _installDir = _pathBox.Text.Trim(); };
            Controls.Add(_pathBox);

            _closeBtnRect = new Rectangle(516, 12, 32, 28);
            _browseRect = new Rectangle(438, 169, 88, 36);
            _chk1Rect = new Rectangle(34, 224, 480, 28);
            _chk2Rect = new Rectangle(34, 258, 480, 28);
            _chk3Rect = new Rectangle(34, 292, 480, 28);
            _primaryBtnRect = new Rectangle(34, 352, 492, 46);
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            try
            {
                int cornerPref = 2; // DWMWCP_ROUND (Windows 11)
                DwmSetWindowAttribute(Handle, 33, ref cornerPref, sizeof(int));
            }
            catch { }
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            base.OnMouseDown(e);
            if (e.Button == MouseButtons.Left && e.Y <= 48 && !_closeBtnRect.Contains(e.Location))
            {
                ReleaseCapture();
                SendMessage(Handle, 0xA1, 0x2, 0);
                return;
            }
            if (e.Button != MouseButtons.Left) return;

            if (_closeBtnRect.Contains(e.Location) && _step != Step.Installing)
            {
                Close();
                return;
            }

            if (_step == Step.Configure)
            {
                if (_browseRect.Contains(e.Location))
                {
                    using (FolderBrowserDialog fbd = new FolderBrowserDialog())
                    {
                        fbd.Description = "Выберите папку для установки VK Музыки";
                        fbd.SelectedPath = _installDir;
                        if (fbd.ShowDialog(this) == DialogResult.OK)
                        {
                            _pathBox.Text = Path.Combine(fbd.SelectedPath, "VKMusic");
                        }
                    }
                    return;
                }
                if (_chk1Rect.Contains(e.Location)) { _chkDesktop = !_chkDesktop; Invalidate(); return; }
                if (_chk2Rect.Contains(e.Location)) { _chkStartMenu = !_chkStartMenu; Invalidate(); return; }
                if (_chk3Rect.Contains(e.Location)) { _chkLaunch = !_chkLaunch; Invalidate(); return; }
                if (_primaryBtnRect.Contains(e.Location))
                {
                    StartInstallAsync();
                    return;
                }
            }
            else if (_step == Step.Done && _primaryBtnRect.Contains(e.Location))
            {
                if (_chkLaunch)
                {
                    string exe = Path.Combine(_installDir, "VK Music.exe");
                    if (File.Exists(exe))
                    {
                        Process.Start(new ProcessStartInfo(exe) { WorkingDirectory = _installDir, UseShellExecute = true });
                    }
                }
                Close();
            }
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            base.OnMouseMove(e);
            bool hp = _primaryBtnRect.Contains(e.Location);
            bool hb = _browseRect.Contains(e.Location);
            bool hc = _closeBtnRect.Contains(e.Location);
            if (hp != _hoverPrimary || hb != _hoverBrowse || hc != _hoverClose)
            {
                _hoverPrimary = hp;
                _hoverBrowse = hb;
                _hoverClose = hc;
                Cursor = (hp || (_step == Step.Configure && (hb || _chk1Rect.Contains(e.Location) || _chk2Rect.Contains(e.Location) || _chk3Rect.Contains(e.Location))) || hc)
                    ? Cursors.Hand
                    : Cursors.Default;
                Invalidate();
            }
        }

        private async void StartInstallAsync()
        {
            if (string.IsNullOrWhiteSpace(_installDir)) return;
            _step = Step.Installing;
            _pathBox.Visible = false;
            _progress = 2;
            _statusText = "Подготовка к установке...";
            Invalidate();

            string dir = _installDir;
            bool desk = _chkDesktop;
            bool start = _chkStartMenu;

            try
            {
                await Task.Run(() =>
                {
                    InstallerCore.StopRunningApp();
                    InstallerCore.ExtractAndRegister(dir, desk, start, (pct, msg) =>
                    {
                        BeginInvoke((Action)(() =>
                        {
                            _progress = pct;
                            _statusText = msg;
                            Invalidate();
                        }));
                    });
                });

                _step = Step.Done;
                _progress = 100;
                _statusText = "VK Музыка готова к работе!";
                Invalidate();
            }
            catch (Exception ex)
            {
                MessageBox.Show(this, "Ошибка при установке:\n" + ex.Message, "Ошибка установки", MessageBoxButtons.OK, MessageBoxIcon.Error);
                _step = Step.Configure;
                _pathBox.Visible = true;
                Invalidate();
            }
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;

            // Мягкое фоновое свечение снизу в фирменных цветах ВК Музыки
            using (GraphicsPath glowPath = new GraphicsPath())
            {
                glowPath.AddEllipse(-80, 250, 720, 320);
                using (PathGradientBrush pgb = new PathGradientBrush(glowPath))
                {
                    pgb.CenterColor = Color.FromArgb(46, 138, 45, 255);
                    pgb.SurroundColors = new[] { Color.FromArgb(0, 10, 10, 15) };
                    g.FillPath(pgb, glowPath);
                }
            }

            // Рамка окна
            using (Pen borderPen = new Pen(Color.FromArgb(38, 255, 255, 255), 1f))
            {
                g.DrawRectangle(borderPen, 0, 0, Width - 1, Height - 1);
            }

            // Кнопка закрытия
            if (_step != Step.Installing)
            {
                if (_hoverClose)
                {
                    using (GraphicsPath cp = RoundRect(_closeBtnRect, 7))
                    using (SolidBrush sb = new SolidBrush(Color.FromArgb(225, 29, 72)))
                        g.FillPath(sb, cp);
                }
                using (Font f = new Font("Segoe UI", 10f))
                using (SolidBrush b = new SolidBrush(_hoverClose ? Color.White : Color.FromArgb(150, 150, 165)))
                {
                    StringFormat sf = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center };
                    g.DrawString("✕", f, b, _closeBtnRect, sf);
                }
            }

            // Фирменная иконка ВК Музыки (градиентный сквиркл + 5 эквалайзер-линий)
            Rectangle logoRect = new Rectangle(34, 36, 56, 56);
            using (GraphicsPath lp = RoundRect(logoRect, 15))
            using (LinearGradientBrush lgb = new LinearGradientBrush(logoRect, Color.FromArgb(0, 119, 255), Color.FromArgb(255, 42, 138), 45f))
            {
                ColorBlend cb = new ColorBlend
                {
                    Positions = new[] { 0f, 0.52f, 1f },
                    Colors = new[] { Color.FromArgb(0, 119, 255), Color.FromArgb(143, 43, 255), Color.FromArgb(255, 42, 138) }
                };
                lgb.InterpolationColors = cb;
                g.FillPath(lgb, lp);
            }
            int[] barHeights = { 12, 24, 32, 22, 12 };
            for (int i = 0; i < 5; i++)
            {
                int bh = barHeights[i];
                int bx = logoRect.X + 13 + i * 7;
                int by = logoRect.Y + (56 - bh) / 2;
                using (GraphicsPath bp = RoundRect(new Rectangle(bx, by, 4, bh), 2))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.FillPath(wb, bp);
            }

            // Заголовок
            using (Font titleFont = new Font("Segoe UI", 17f, FontStyle.Bold))
            using (SolidBrush wb = new SolidBrush(Color.White))
                g.DrawString("VK Музыка", titleFont, wb, 104, 35);

            using (Font subFont = new Font("Segoe UI", 9.5f))
            using (SolidBrush gb = new SolidBrush(Color.FromArgb(155, 155, 172)))
                g.DrawString("Десктопный плеер музыки и подкастов • Версия v" + Program.AppVersion + " (Windows x64)", subFont, gb, 106, 68);

            if (_step == Step.Configure)
            {
                using (Font lblFont = new Font("Segoe UI", 9f, FontStyle.Bold))
                using (SolidBrush lb = new SolidBrush(Color.FromArgb(170, 170, 188)))
                    g.DrawString("ПАПКА УСТАНОВКИ", lblFont, lb, 34, 146);

                Rectangle inputBg = new Rectangle(34, 169, 396, 36);
                using (GraphicsPath ip = RoundRect(inputBg, 9))
                using (SolidBrush ib = new SolidBrush(Color.FromArgb(20, 20, 28)))
                using (Pen ipen = new Pen(Color.FromArgb(40, 255, 255, 255)))
                {
                    g.FillPath(ib, ip);
                    g.DrawPath(ipen, ip);
                }

                using (GraphicsPath brp = RoundRect(_browseRect, 9))
                using (SolidBrush brb = new SolidBrush(_hoverBrowse ? Color.FromArgb(40, 40, 54) : Color.FromArgb(26, 26, 36)))
                using (Pen brpen = new Pen(Color.FromArgb(50, 255, 255, 255)))
                {
                    g.FillPath(brb, brp);
                    g.DrawPath(brpen, brp);
                }
                DrawCenteredText(g, "Обзор...", _browseRect, new Font("Segoe UI", 9f, FontStyle.Bold), Color.White);

                DrawModernCheckbox(g, _chk1Rect, _chkDesktop, "Создать ярлык «VK Музыка» на Рабочем столе");
                DrawModernCheckbox(g, _chk2Rect, _chkStartMenu, "Добавить в меню «Пуск» и системный поиск Windows");
                DrawModernCheckbox(g, _chk3Rect, _chkLaunch, "Запустить плеер сразу после завершения установки");

                DrawGradientButton(g, _primaryBtnRect, "Установить VK Музыку", _hoverPrimary);
            }
            else if (_step == Step.Installing)
            {
                using (Font stFont = new Font("Segoe UI", 11f, FontStyle.Bold))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.DrawString("Выполняется установка...", stFont, wb, 34, 176);

                using (Font detFont = new Font("Segoe UI", 9.5f))
                using (SolidBrush gb = new SolidBrush(Color.FromArgb(165, 165, 182)))
                    g.DrawString(_statusText, detFont, gb, 34, 204);

                Rectangle rail = new Rectangle(34, 238, 492, 12);
                using (GraphicsPath rp = RoundRect(rail, 6))
                using (SolidBrush rb = new SolidBrush(Color.FromArgb(26, 26, 36)))
                    g.FillPath(rb, rp);

                int fillW = Math.Max(14, (int)Math.Round(492.0 * _progress / 100.0));
                Rectangle fill = new Rectangle(34, 238, fillW, 12);
                using (GraphicsPath fp = RoundRect(fill, 6))
                using (LinearGradientBrush lgb = new LinearGradientBrush(rail, Color.FromArgb(0, 119, 255), Color.FromArgb(255, 42, 138), 0f))
                    g.FillPath(lgb, fp);

                using (Font pctFont = new Font("Segoe UI", 10f, FontStyle.Bold))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.DrawString(_progress + "%", pctFont, wb, 488, 204);
            }
            else if (_step == Step.Done)
            {
                Rectangle badge = new Rectangle(34, 160, 492, 118);
                using (GraphicsPath bp = RoundRect(badge, 14))
                using (SolidBrush bb = new SolidBrush(Color.FromArgb(18, 22, 30)))
                using (Pen bpen = new Pen(Color.FromArgb(80, 120, 80, 255)))
                {
                    g.FillPath(bb, bp);
                    g.DrawPath(bpen, bp);
                }

                using (Font okFont = new Font("Segoe UI", 13.5f, FontStyle.Bold))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.DrawString("✓ Установка успешно завершена!", okFont, wb, 54, 182);

                using (Font infoFont = new Font("Segoe UI", 9.5f))
                using (SolidBrush gb = new SolidBrush(Color.FromArgb(170, 170, 188)))
                    g.DrawString("Приложение зарегистрировано в системе Windows, поддерживает мультимедиа-\nклавиши (SMTC), работу в трее с 0% ЦП и автообновление с GitHub.", infoFont, gb, 54, 216);

                DrawModernCheckbox(g, _chk3Rect, _chkLaunch, "Запустить VK Музыку при выходе из установщика");
                DrawGradientButton(g, _primaryBtnRect, _chkLaunch ? "Готово — Запустить VK Музыку" : "Завершить", _hoverPrimary);
            }
        }

        private static void DrawModernCheckbox(Graphics g, Rectangle row, bool isChecked, string text)
        {
            Rectangle box = new Rectangle(row.X, row.Y + 4, 20, 20);
            using (GraphicsPath bp = RoundRect(box, 6))
            {
                if (isChecked)
                {
                    using (LinearGradientBrush lgb = new LinearGradientBrush(box, Color.FromArgb(0, 119, 255), Color.FromArgb(160, 50, 255), 45f))
                        g.FillPath(lgb, bp);
                    using (Pen checkPen = new Pen(Color.White, 2.1f) { StartCap = LineCap.Round, EndCap = LineCap.Round })
                    {
                        g.DrawLines(checkPen, new[]
                        {
                            new Point(box.X + 5, box.Y + 10),
                            new Point(box.X + 9, box.Y + 14),
                            new Point(box.X + 15, box.Y + 6)
                        });
                    }
                }
                else
                {
                    using (SolidBrush sb = new SolidBrush(Color.FromArgb(22, 22, 30)))
                    using (Pen pen = new Pen(Color.FromArgb(65, 255, 255, 255)))
                    {
                        g.FillPath(sb, bp);
                        g.DrawPath(pen, bp);
                    }
                }
            }
            using (Font f = new Font("Segoe UI", 9.5f))
            using (SolidBrush tb = new SolidBrush(Color.FromArgb(228, 228, 238)))
                g.DrawString(text, f, tb, row.X + 30, row.Y + 4);
        }

        private static void DrawGradientButton(Graphics g, Rectangle rect, string label, bool hover)
        {
            using (GraphicsPath gp = RoundRect(rect, 11))
            using (LinearGradientBrush lgb = new LinearGradientBrush(rect,
                hover ? Color.FromArgb(25, 135, 255) : Color.FromArgb(0, 119, 255),
                hover ? Color.FromArgb(255, 65, 155) : Color.FromArgb(255, 42, 138), 0f))
            {
                ColorBlend cb = new ColorBlend
                {
                    Positions = new[] { 0f, 0.52f, 1f },
                    Colors = new[]
                    {
                        hover ? Color.FromArgb(25, 135, 255) : Color.FromArgb(0, 119, 255),
                        hover ? Color.FromArgb(160, 60, 255) : Color.FromArgb(143, 43, 255),
                        hover ? Color.FromArgb(255, 65, 155) : Color.FromArgb(255, 42, 138)
                    }
                };
                lgb.InterpolationColors = cb;
                g.FillPath(lgb, gp);
            }
            DrawCenteredText(g, label, rect, new Font("Segoe UI", 11f, FontStyle.Bold), Color.White);
        }

        private static void DrawCenteredText(Graphics g, string text, Rectangle rect, Font font, Color color)
        {
            using (font)
            using (SolidBrush b = new SolidBrush(color))
            {
                StringFormat sf = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center };
                g.DrawString(text, font, b, rect, sf);
            }
        }

        private static GraphicsPath RoundRect(Rectangle r, int radius)
        {
            int d = radius * 2;
            GraphicsPath gp = new GraphicsPath();
            gp.AddArc(r.X, r.Y, d, d, 180, 90);
            gp.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            gp.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            gp.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            gp.CloseFigure();
            return gp;
        }
    }
}
