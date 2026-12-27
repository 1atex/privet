Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C")]
class ActivationManager {}
[ComImport, Guid("2E941141-7F97-4756-BA1D-9DECDE894A3D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
interface IActivationManager {
    void ActivateApplication([MarshalAs(UnmanagedType.LPWStr)]string app,
        [MarshalAs(UnmanagedType.LPWStr)]string args, uint options, out uint pid);
}
public static class PrivetLaunch {
    public static uint Open(string app,string args) {
        uint pid;
        ((IActivationManager)new ActivationManager()).ActivateApplication(app,args,0,out pid);
        return pid;
    }
}
'@
