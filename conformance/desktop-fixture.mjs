import {execFileSync,spawn} from 'node:child_process'
import path from 'node:path'
import {fileURLToPath} from 'node:url'

// Use a private executable in each suite's disposable directory. The system
// shell can have a different desktop access level from the plugins under test.
export function desktopFixture(dir,mode,env={}) {
  const framework=path.join(process.env.SystemRoot,'Microsoft.NET','Framework64','v4.0.30319')
  const exe=path.join(dir,'RmtFixture.exe')
  execFileSync(path.join(framework,'csc.exe'),['/nologo','/target:winexe','/out:'+exe,
    '/lib:'+path.join(framework,'WPF'),
    '/reference:WindowsBase.dll,PresentationCore.dll,PresentationFramework.dll,System.Xaml.dll,System.Drawing.dll,System.Windows.Forms.dll',
    fileURLToPath(new URL('./DesktopFixture.cs',import.meta.url))],{windowsHide:true,timeout:15000})
  return spawn(exe,[mode],{cwd:dir,windowsHide:true,timeout:50000,
    stdio:['ignore','pipe','inherit'],env:{...process.env,...env}})
}
