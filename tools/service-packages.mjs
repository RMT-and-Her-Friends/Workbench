// The same distribution inventory drives the build, staging and test commands.
import {execFileSync} from 'node:child_process'
import {nativeServices} from './release/release-sources.mjs'
import {fileURLToPath} from 'node:url'

export const servicePackages=nativeServices()

if(process.argv[1]===fileURLToPath(import.meta.url)){
  const task=process.argv[2]
  if(!['build','test'].includes(task))throw Error('请选择 build 或 test。')
  if(servicePackages.length)execFileSync(process.env.CARGO||'cargo',[task,'--locked',
    ...servicePackages.flatMap(id=>['-p',id]),...task==='test'?['--all-targets']:[]],
    {cwd:fileURLToPath(new URL('../',import.meta.url)),stdio:'inherit',windowsHide:true})
}
