import {copyFile,mkdir,writeFile} from 'node:fs/promises'
import path from 'node:path'

// Tests own the temporary profile. Only create the package here, then let
// the real plugin manager inspect it and perform the activation review.
export async function installWriter(home,settings={},{jsonl=false}={}){
  const dir=path.join(home,'plugins','writer')
  await mkdir(dir,{recursive:true})
  const schema='https://agent-plugins.org/schemas/1.1.0/'
  await writeFile(path.join(dir,'plugin.json'),JSON.stringify({
    $schema:schema+'plugin.schema.json',name:'writer',version:'1.0.0',extensions:{'local.rmt.workbench':settings}
  }))
  await copyFile(new URL('write-operations.mjs',import.meta.url),path.join(dir,'writer.mjs'))
  const store={type:'stdio',command:'node',args:['writer.mjs']}
  if(jsonl)store.env={WRITER_APPEND_JSONL:jsonl==='partial'?'partial':'1'}
  await writeFile(path.join(dir,'mcp.json'),JSON.stringify({$schema:schema+'mcp.schema.json',mcpServers:{store}}))
}
