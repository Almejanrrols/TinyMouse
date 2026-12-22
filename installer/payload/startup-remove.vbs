' TinyMouse - quitar el arranque con Windows.
' Elimina la tarea programada "TinyMouse" y el lanzador antiguo de la carpeta
' Inicio. Requiere elevacion para eliminar la tarea, pero no instala nada.

Option Explicit

Const TASK_NAME = "TinyMouse"

Dim fso, shell, appDir, oldLauncher, elevated, elevatedLauncher

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
If fso Is Nothing Or shell Is Nothing Then WScript.Quit 1

appDir = fso.GetParentFolderName(WScript.ScriptFullName)
oldLauncher = fso.BuildPath(shell.SpecialFolders("Startup"), "tinymouse.vbs")

elevated = False
If WScript.Arguments.Count >= 1 Then
    If LCase(WScript.Arguments(0)) = "--elevated" Then elevated = True
End If

If Not elevated Then
    Dim wscriptPath, arguments
    wscriptPath = shell.ExpandEnvironmentStrings("%SystemRoot%\System32\wscript.exe")
    arguments = """" & WScript.ScriptFullName & """ --elevated """ & oldLauncher & """"
    On Error Resume Next
    CreateObject("Shell.Application").ShellExecute wscriptPath, arguments, appDir, "runas", 0
    WScript.Quit 0
End If

If WScript.Arguments.Count >= 2 Then
    elevatedLauncher = WScript.Arguments(1)
Else
    elevatedLauncher = oldLauncher
End If

DeleteTask
RemoveLauncher oldLauncher
If StrComp(oldLauncher, elevatedLauncher, vbTextCompare) <> 0 Then
    RemoveLauncher elevatedLauncher
End If

WScript.Quit 0

Sub DeleteTask()
    On Error Resume Next
    Dim service, root

    Set service = CreateObject("Schedule.Service")
    If Err.Number <> 0 Then Exit Sub

    service.Connect
    If Err.Number <> 0 Then Exit Sub

    Set root = service.GetFolder("\")
    If Err.Number <> 0 Then Exit Sub

    root.DeleteTask TASK_NAME, 0
End Sub

Sub RemoveLauncher(ByVal path)
    On Error Resume Next
    If Len(path) > 0 Then
        If fso.FileExists(path) Then fso.DeleteFile path, True
    End If
End Sub
