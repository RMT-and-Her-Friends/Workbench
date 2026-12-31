import {build} from 'esbuild'
import {copyFile,mkdir,readFile} from 'node:fs/promises'

await mkdir('dist',{recursive:true})
const license=await readFile('node_modules/nanoid/LICENSE','utf8')
await build({
  entryPoints:['src/main.ts'],bundle:true,format:'esm',platform:'browser',target:'es2022',
  outfile:'dist/main.js',banner:{js:'/*! nanoid\n'+license+'\n*/'}
})
await copyFile('plugin.json','dist/plugin.json')
await copyFile('ui/layout.html','dist/layout.html')
await copyFile('ui/components.css','dist/style.css')
