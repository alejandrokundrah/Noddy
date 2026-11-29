# SPDX-License-Identifier: GPL-3.0-or-later
# Run elevated, once, by virtual_display.rs: installs the Virtual Display Driver
# (https://github.com/VirtualDrivers/Virtual-Display-Driver, MIT, signed by SignPath
# Foundation, an IddCx driver), leaves its monitor switched off, and adds two scheduled
# tasks (\Noddy\Display on / off, run as SYSTEM) that this user may start without a prompt.
# The values below the marker are put in front of this text by the app; the result goes to
# $Out (an administrator-only folder), where the app reads it.
$ErrorActionPreference = 'Stop'
$HwId = 'Root\MttVDD'
$dir = Join-Path $env:ProgramData 'Noddy\vdd'
$Out = Join-Path $dir 'result.txt'
try {
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  Remove-Item -LiteralPath $Out -Force -ErrorAction SilentlyContinue
  # Copied into this administrator-only folder first, then checked, so the file the user's
  # process wrote can't change between the check and its use.
  $zip = Join-Path $dir 'driver.zip'
  Copy-Item -LiteralPath $Download -Destination $zip -Force
  if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne $Sha256) { throw 'the driver download has the wrong checksum' }
  Expand-Archive -Path $zip -DestinationPath $dir -Force
  $pkg = Join-Path $dir 'VirtualDisplayDriver'
  $inf = Join-Path $pkg 'MttVDD.inf'

  # Trust the publisher, only after Windows says the catalog signature is valid.
  $sig = Get-AuthenticodeSignature (Join-Path $pkg 'mttvdd.cat')
  if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notmatch 'CN=SignPath Foundation') { throw 'the driver signature is not valid' }
  $store = New-Object Security.Cryptography.X509Certificates.X509Store('TrustedPublisher', 'LocalMachine')
  $store.Open('ReadWrite'); $store.Add($sig.SignerCertificate); $store.Close()

  # The driver's settings folder: keep an existing one.
  $cfg = 'C:\VirtualDisplayDriver'
  New-Item -ItemType Directory -Force -Path $cfg | Out-Null
  if (-not (Test-Path (Join-Path $cfg 'vdd_settings.xml'))) { Copy-Item (Join-Path $pkg 'vdd_settings.xml') $cfg }

  $find = { Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains $HwId } }
  if (-not (& $find)) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class NoddyRootDevice {
  [StructLayout(LayoutKind.Sequential)]
  struct SP_DEVINFO_DATA { public int cbSize; public Guid ClassGuid; public int DevInst; public IntPtr Reserved; }
  [DllImport("setupapi.dll", SetLastError = true)]
  static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid g, IntPtr h);
  [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool SetupDiCreateDeviceInfoW(IntPtr set, string name, ref Guid cls, string desc, IntPtr hwnd, int flags, ref SP_DEVINFO_DATA data);
  [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool SetupDiSetDeviceRegistryPropertyW(IntPtr set, ref SP_DEVINFO_DATA data, int prop, byte[] buf, int size);
  [DllImport("setupapi.dll", SetLastError = true)]
  static extern bool SetupDiCallClassInstaller(int fn, IntPtr set, ref SP_DEVINFO_DATA data);
  [DllImport("setupapi.dll", SetLastError = true)]
  static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);
  [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool SetupDiGetINFClassW(string inf, ref Guid g, StringBuilder name, int size, out int req);
  [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool UpdateDriverForPlugAndPlayDevicesW(IntPtr hwnd, string hwid, string inf, int flags, out bool reboot);
  // Like devcon install: a root-enumerated device with this hardware id, then the driver on it.
  // Returns 0 or the Windows error.
  public static int Add(string inf, string hwid) {
    Guid cls = Guid.Empty; var name = new StringBuilder(256); int req;
    if (!SetupDiGetINFClassW(inf, ref cls, name, 256, out req)) return Marshal.GetLastWin32Error();
    IntPtr set = SetupDiCreateDeviceInfoList(ref cls, IntPtr.Zero);
    if (set == new IntPtr(-1)) return Marshal.GetLastWin32Error();
    try {
      var data = new SP_DEVINFO_DATA(); data.cbSize = Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
      if (!SetupDiCreateDeviceInfoW(set, name.ToString(), ref cls, null, IntPtr.Zero, 1, ref data)) return Marshal.GetLastWin32Error();
      byte[] id = Encoding.Unicode.GetBytes(hwid + "\0\0");
      if (!SetupDiSetDeviceRegistryPropertyW(set, ref data, 1, id, id.Length)) return Marshal.GetLastWin32Error();
      if (!SetupDiCallClassInstaller(0x19, set, ref data)) return Marshal.GetLastWin32Error();
      bool reboot;
      if (!UpdateDriverForPlugAndPlayDevicesW(IntPtr.Zero, hwid, inf, 1, out reboot)) return Marshal.GetLastWin32Error();
      return 0;
    } finally { SetupDiDestroyDeviceInfoList(set); }
  }
}
'@
    $code = [NoddyRootDevice]::Add($inf, $HwId)
    if ($code -ne 0) {
      $hex = '{0:X8}' -f $code
      if ($hex -eq '800B0109' -or $code -eq 577) { throw 'Windows refused the driver''s signature' }
      throw ('the display driver did not install (Windows error ' + $code + ', see C:\Windows\INF\setupapi.dev.log)')
    }
    Start-Sleep -Seconds 3
  }
  & $find | Disable-PnpDevice -Confirm:$false

  # Scheduled tasks: SYSTEM runs Enable/Disable-PnpDevice; this user may read and run them.
  $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
  $svc = New-Object -ComObject Schedule.Service
  $svc.Connect()
  $root = $svc.GetFolder('\')
  try { $folder = $root.GetFolder('Noddy') } catch { $folder = $root.CreateFolder('Noddy') }
  $sddl = "D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;$UserSid)"
  foreach ($t in @(@('Display on', 'Enable'), @('Display off', 'Disable'))) {
    $cmd = "Get-PnpDevice -Class Display | Where-Object { `$_.HardwareID -contains '$HwId' } | $($t[1])-PnpDevice -Confirm:`$false"
    $def = $svc.NewTask(0)
    $def.RegistrationInfo.Description = 'Noddy: switch the virtual monitor used for an extended display'
    $def.Settings.ExecutionTimeLimit = 'PT2M'
    $def.Settings.DisallowStartIfOnBatteries = $false
    $def.Settings.StopIfGoingOnBatteries = $false
    $def.Settings.MultipleInstances = 1
    $a = $def.Actions.Create(0)
    $a.Path = $ps
    $a.Arguments = '-NoProfile -NonInteractive -Command "' + $cmd + '"'
    $folder.RegisterTaskDefinition($t[0], $def, 6, 'SYSTEM', $null, 5, $sddl) | Out-Null
  }
  Set-Content -LiteralPath $Out -Value 'ok' -Encoding UTF8
} catch {
  Set-Content -LiteralPath $Out -Value ('error: ' + $_.Exception.Message) -Encoding UTF8
  exit 1
}
