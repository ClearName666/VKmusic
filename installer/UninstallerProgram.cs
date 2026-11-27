using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("Удаление VK Музыки")]
[assembly: AssemblyDescription("Деинсталлятор приложения VK Музыка")]
[assembly: AssemblyCompany("VK Music Desktop")]
[assembly: AssemblyProduct("VK Музыка")]
[assembly: AssemblyVersion("1.0.0.0")]
[assembly: AssemblyFileVersion("1.0.0.0")]

namespace VKMusicUninstaller
{
    internal static class Program
    {
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        private const string UninstallRegKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\VKMusicDesktop";

        [STAThread]
        private static int Main(string[] args)
        {
            try { SetProcessDPIAware(); } catch { }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            bool silent = false;
            string targetDir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);

            foreach (string a in args)
            {
                if (a.Equals("--silent", StringComparison.OrdinalIgnoreCase) || a.Equals("/S", StringComparison.OrdinalIgnoreCase))
                    silent = true;
                else if (a.StartsWith("--dir=", StringComparison.OrdinalIgnoreCase))
                    targetDir = a.Substring(6).Trim('"');
            }

            // Чтобы файл деинсталлятора не блокировал удаление собственной папки, перезапускаем копию из %TEMP%
            string tempDir = Path.GetTempPath().TrimEnd('\\');
            if (!targetDir.StartsWith(tempDir, StringComparison.OrdinalIgnoreCase) && args.Length > 0 && !Array.Exists(args, x => x == "--from-temp"))
            {
                string selfPath = Assembly.GetExecutingAssembly().Location;
                string tempCopy = Path.Combine(Path.GetTempPath(), "VKMusic-Uninstall-" + Guid.NewGuid().ToString("N").Substring(0, 8) + ".exe");
                File.Copy(selfPath, tempCopy, true);
                string launchArgs = "--from-temp --dir=\"" + targetDir + "\"" + (silent ? " --silent" : "");
                Process.Start(new ProcessStartInfo(tempCopy, launchArgs) { UseShellExecute = false });
                return 0;
            }

            bool removeUserData = false;
            if (!silent)
            {
                DialogResult dr = MessageBox.Show(
                    "Вы действительно хотите удалить приложение «VK Музыка» с вашего компьютера?",
                    "Удаление VK Музыки",
                    MessageBoxButtons.YesNo,
                    MessageBoxIcon.Question
                );
                if (dr != DialogResult.Yes) return 0;

                DialogResult drData = MessageBox.Show(
                    "Удалить также сохраненную сессию входа и настройки оформления?",
                    "Удаление данных профиля",
                    MessageBoxButtons.YesNo,
                    MessageBoxIcon.Question
                );
                removeUserData = (drData == DialogResult.Yes);
            }

            StopRunningPlayer(targetDir);

            try
            {
                string desktopLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "VK Музыка.lnk");
                string startLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "VK Музыка.lnk");
                if (File.Exists(desktopLnk)) File.Delete(desktopLnk);
                if (File.Exists(startLnk)) File.Delete(startLnk);
            }
            catch { }

            try
            {
                Registry.CurrentUser.DeleteSubKeyTree(UninstallRegKey, false);
            }
            catch { }

            if (removeUserData)
            {
                try
                {
                    string appData = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "VKMusicDesktop");
                    if (Directory.Exists(appData)) Directory.Delete(appData, true);
                }
                catch { }
            }

            for (int attempt = 0; attempt < 10; attempt++)
            {
                try
                {
                    if (Directory.Exists(targetDir))
                        Directory.Delete(targetDir, true);
                    break;
                }
                catch
                {
                    Thread.Sleep(350);
                }
            }

            if (!silent)
            {
                MessageBox.Show("Приложение «VK Музыка» успешно удалено.", "Удаление завершено", MessageBoxButtons.OK, MessageBoxIcon.Information);
            }

            // Самоудаление временной копии через cmd
            try
            {
                string me = Assembly.GetExecutingAssembly().Location;
                if (me.StartsWith(Path.GetTempPath(), StringComparison.OrdinalIgnoreCase))
                {
                    Process.Start(new ProcessStartInfo("cmd.exe", "/C ping 127.0.0.1 -n 2 > nul & del /F /Q \"" + me + "\"")
                    {
                        CreateNoWindow = true,
                        UseShellExecute = false,
                        WindowStyle = ProcessWindowStyle.Hidden
                    });
                }
            }
            catch { }

            return 0;
        }

        private static void StopRunningPlayer(string installDir)
        {
            try
            {
                foreach (Process p in Process.GetProcessesByName("VK Music"))
                {
                    try
                    {
                        p.Kill();
                        p.WaitForExit(3000);
                    }
                    catch { }
                }
            }
            catch { }
        }
    }
}
