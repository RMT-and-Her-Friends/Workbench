import {execFileSync} from 'node:child_process'
import {lstatSync} from 'node:fs'

export function zipFiles(cwd,zip,entries){
  const stat=lstatSync(zip,{throwIfNoEntry:false})
  if(stat&&(!stat.isFile()||stat.nlink!==1))throw Error('Unsafe output: '+zip)
  const options={cwd,windowsHide:true,stdio:'pipe'}
  if(process.platform==='win32'){
    execFileSync('tar.exe',['-a','-cf',zip,'--',...entries],options)
  }else{
    execFileSync('python3',['-c',
      'import sys,zipfile\nwith zipfile.ZipFile(sys.argv[1],"w",zipfile.ZIP_DEFLATED) as z:\n for f in sys.argv[2:]: z.write(f,f)',
      zip,...entries],options)
  }
}
