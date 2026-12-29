// Parse ES modules in a single process without linking or running them.
import {readFileSync} from 'node:fs'
import {spawnSync} from 'node:child_process'
import {SourceTextModule} from 'node:vm'

for(const file of process.argv.slice(2)){
  try{
    new SourceTextModule(readFileSync(file,'utf8'),{identifier:file})
  }catch(error){
    // Use the CLI only to print a diagnostic with a source line and caret.
    const detail=spawnSync(process.execPath,['--check',file],{windowsHide:true,encoding:'utf8'})
    console.error(detail.stderr||file+' '+error.message)
    process.exitCode=1
  }
}
