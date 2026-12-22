' TinyMouse - cierre limpio.
' Intenta cerrar sin UAC; si el proceso esta elevado, se relanza elevado.
' Si el cierre limpio no funciona, termina solo el PID capturado.

Option Explicit

Dim fso, shell, wmi, appDir, exePath, pid, elevated

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
Set wmi = GetObject("winmgmts:\\.\root\cimv2")

elevated = False
If WScript.Arguments.Count >= 1 Then
    If LCase(WScript.Arguments(0)) = "--elevated" Then elevated = True
End If

pid = FindPid()
If pid = 0 Then WScript.Quit 0

appDir = fso.GetParentFolderName(WScript.ScriptFullName)
exePath = fso.BuildPath(appDir, "TinyMouse.exe")

' Primer intento: evento nombrado. Funciona si TinyMouse no esta elevado
' o si el objeto es accesible desde la integridad actual.
SignalClose exePath

If WaitForExit(pid, 12) Then WScript.Quit 0

If Not elevated Then
    ' TinyMouse corre elevado: el evento de alto nivel no es accesible desde
    ' un proceso normal. Relanza este script con UAC para poder cerrarlo.
    Dim wscriptPath, arguments
    wscriptPath = shell.ExpandEnvironmentStrings("%SystemRoot%\System32\wscript.exe")
    arguments = """" & WScript.ScriptFullName & """ --elevated"
    On Error Resume Next
    CreateObject("Shell.Application").ShellExecute wscriptPath, arguments, appDir, "runas", 0
    WScript.Quit 0
End If

' Ya elevado: segundo intento y, si sigue vivo, terminacion limitada al PID.
SignalClose exePath
If WaitForExit(pid, 12) Then WScript.Quit 0

Dim process
For Each process In wmi.ExecQuery("SELECT ProcessId FROM Win32_Process WHERE ProcessId = " & pid)
    process.Terminate()
Next

WScript.Quit 0

Sub SignalClose(ByVal path)
    On Error Resume Next
    shell.Run """" & path & """ --close", 0, True
End Sub

Function WaitForExit(ByVal id, ByVal attempts)
    Dim i
    WaitForExit = False
    For i = 1 To attempts
        If Not ProcessExists(id) Then
            WaitForExit = True
            Exit Function
        End If
        WScript.Sleep 150
    Next
End Function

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
