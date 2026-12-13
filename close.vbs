' TinyMouse - cierre silencioso.
' Solicita al proceso TinyMouse.exe que se cierre de forma limpia.
' Windows libera el hook global automaticamente al terminar el proceso.

Option Explicit

Dim fso, shell, wmi, exePath, pid, i, process

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")

pid = FindPid()
If pid = 0 Then
    WScript.Quit 0
End If

' TinyMouse.exe --close signals the running instance (no window is shown).
exePath = fso.BuildPath(fso.GetParentFolderName(WScript.ScriptFullName), "TinyMouse.exe")
On Error Resume Next
shell.Run """" & exePath & """ --close", 0, True
On Error GoTo 0

' Wait for the clean shutdown (up to ~1.8 seconds).
For i = 1 To 12
    If Not ProcessExists(pid) Then
        WScript.Quit 0
    End If
    WScript.Sleep 150
Next

' Fallback for a hung instance. Still restricted to the captured PID.
For Each process In wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE ProcessId = " & pid)
    process.Terminate()
Next

Function FindPid()
    Dim processes, item
    FindPid = 0
    Set processes = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE Name = 'TinyMouse.exe'")
    For Each item In processes
        FindPid = CLng(item.ProcessId)
    Next
End Function

Function ProcessExists(ByVal id)
    Dim processes, item
    ProcessExists = False
    Set processes = wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE ProcessId = " & id)
    For Each item In processes
        ProcessExists = True
    Next
End Function
