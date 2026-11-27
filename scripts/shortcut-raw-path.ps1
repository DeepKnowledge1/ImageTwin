param([Parameter(Mandatory)][string]$LiteralPath)

$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
using System.Text;

public static class ImageTwinShortcutInspection
{
    [ComImport]
    [Guid("000214F9-0000-0000-C000-000000000046")]
    [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellLinkPath
    {
        [PreserveSig]
        int GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] StringBuilder path,
                    int capacity, IntPtr findData, uint flags);
    }

    public static string GetRawPath(string file)
    {
        var clsid = new Guid("00021401-0000-0000-C000-000000000046");
        object link = Activator.CreateInstance(Type.GetTypeFromCLSID(clsid));
        try
        {
            ((IPersistFile)link).Load(file, 0); // STGM_READ
            var path = new StringBuilder(260);
            Marshal.ThrowExceptionForHR(
                ((IShellLinkPath)link).GetPath(path, path.Capacity, IntPtr.Zero, 4)); // SLGP_RAWPATH
            return path.ToString();
        }
        finally
        {
            Marshal.FinalReleaseComObject(link);
        }
    }
}
'@

[ImageTwinShortcutInspection]::GetRawPath((Resolve-Path -LiteralPath $LiteralPath).ProviderPath)
