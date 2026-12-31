// 产品只编译目标清单内的程序，工作区内保留的历史实现由回归测试单独构建。
import {execFileSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import {fileURLToPath} from 'node:url'
import {nativeServices} from './release/release-sources.mjs'

export function productPackages(platform=process.platform){
  const tools=JSON.parse(readFileSync(new URL('../packs/bundled.json',import.meta.url)))
  return ['rmt-workbench',...tools.filter(t=>t.platform==='all'||platform==='win32'&&t.platform==='windows').map(t=>t.name),...nativeServices()]
}

if(process.argv[1]===fileURLToPath(import.meta.url)){
  const args=process.argv.slice(2)
  if(args.some(flag=>!['--release','--test'].includes(flag)))throw Error('只支持 --release 和 --test')
  execFileSync(process.env.CARGO||'cargo',['build','--locked',...productPackages().flatMap(name=>['-p',name]),
    ...(args.includes('--release')?['--release']:[]),...(args.includes('--test')?['--features','distribution-test']:[])],
    {cwd:fileURLToPath(new URL('../',import.meta.url)),stdio:'inherit',windowsHide:true})
}
