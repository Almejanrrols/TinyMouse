' TinyMouse - arranque con Windows mediante una tarea programada elevada.
' Ejecuta este script una vez como administrador. Crea la tarea "TinyMouse",
' que se inicia al iniciar sesion con privilegios maximos y sin preguntar UAC.
' Tambien elimina el lanzador antiguo de la carpeta Inicio, si existe.
' No instala servicios ni drivers.

Option Explicit

Const TASK_NAME = "TinyMouse"
Const TASK_CREATE_OR_UPDATE = 6
Const TASK_LOGON_INTERACTIVE_TOKEN = 3
Const TASK_RUNLEVEL_HIGHEST = 1
Const TASK_TRIGGER_LOGON = 9
Const TASK_ACTION_EXEC = 0
Const TASK_INSTANCES_IGNORE_NEW = 2

Dim fso, shell, appDir, exePath, oldLauncher, elevated, elevatedLauncher

Set fso = CreateObject("Scripting.FileSystemObject")
Set shell = CreateObject("WScript.Shell")
If fso Is Nothing Or shell Is Nothing Then WScript.Quit 1

appDir = fso.GetParentFolderName(WScript.ScriptFullName)
exePath = fso.BuildPath(appDir, "TinyMouse.exe")
If Not fso.FileExists(exePath) Then WScript.Quit 1

' Ruta del lanzador que usaban versiones anteriores.
oldLauncher = fso.BuildPath(shell.SpecialFolders("Startup"), "tinymouse.vbs")

elevated = False
If WScript.Arguments.Count >= 1 Then
    If LCase(WScript.Arguments(0)) = "--elevated" Then elevated = True
End If

If Not elevated Then
    ' Relanza este mismo script con UAC. Usa el wscript de 64 bits.
    Dim wscriptPath, arguments
    wscriptPath = shell.ExpandEnvironmentStrings("%SystemRoot%\System32\wscript.exe")
    arguments = """" & WScript.ScriptFullName & """ --elevated """ & oldLauncher & """"
    On Error Resume Next
    CreateObject("Shell.Application").ShellExecute wscriptPath, arguments, appDir, "runas", 0
    WScript.Quit 0
End If

' El proceso elevado puede recibir la ruta original de la carpeta Inicio
' cuando UAC se autentica con otra cuenta de administrador.
If WScript.Arguments.Count >= 2 Then
    elevatedLauncher = WScript.Arguments(1)
Else
    elevatedLauncher = oldLauncher
End If

RemoveLauncher oldLauncher
If StrComp(oldLauncher, elevatedLauncher, vbTextCompare) <> 0 Then
    RemoveLauncher elevatedLauncher
End If

If Not RegisterTask() Then
    WScript.Quit 1
End If

WScript.Quit 0

Sub RemoveLauncher(ByVal path)
    On Error Resume Next
    If Len(path) > 0 Then
        If fso.FileExists(path) Then fso.DeleteFile path, True
    End If
End Sub

Function RegisterTask()
    RegisterTask = False
    On Error Resume Next

    Dim service, root, task, principal, action, trigger, user

    Set service = CreateObject("Schedule.Service")
    If Err.Number <> 0 Then Exit Function

    service.Connect
    If Err.Number <> 0 Then Exit Function

    Set root = service.GetFolder("\")
    If Err.Number <> 0 Then Exit Function

    Set task = service.NewTask(0)
    If Err.Number <> 0 Then Exit Function

    Err.Clear
    task.RegistrationInfo.Description = "TinyMouse - mouse button remapper (elevated)"
    task.Settings.DisallowStartIfOnBatteries = False
    task.Settings.StopIfGoingOnBatteries = False
    task.Settings.ExecutionTimeLimit = "PT0S"
    task.Settings.MultipleInstances = TASK_INSTANCES_IGNORE_NEW
    task.Settings.StartWhenAvailable = True
    task.Settings.Enabled = True
    If Err.Number <> 0 Then Exit Function

    Set principal = task.Principal
    principal.LogonType = TASK_LOGON_INTERACTIVE_TOKEN
    principal.RunLevel = TASK_RUNLEVEL_HIGHEST
    user = shell.ExpandEnvironmentStrings("%USERDOMAIN%\%USERNAME%")
    principal.UserId = user
    If Err.Number <> 0 Then Exit Function

    Set action = task.Actions.Create(TASK_ACTION_EXEC)
    action.Path = exePath
    action.WorkingDirectory = appDir
    If Err.Number <> 0 Then Exit Function

    Set trigger = task.Triggers.Create(TASK_TRIGGER_LOGON)
    trigger.UserId = user
    If Err.Number <> 0 Then Exit Function

    Err.Clear
    root.RegisterTaskDefinition TASK_NAME, task, TASK_CREATE_OR_UPDATE, "", "", TASK_LOGON_INTERACTIVE_TOKEN
    If Err.Number <> 0 Then Exit Function

    ' Verifica que la tarea haya quedado con privilegios maximos.
    Set task = root.GetTask(TASK_NAME)
    If Err.Number <> 0 Then Exit Function
    If task.Definition.Principal.RunLevel <> TASK_RUNLEVEL_HIGHEST Then
        root.DeleteTask TASK_NAME, 0
        Exit Function
    End If

    RegisterTask = True
End Function
