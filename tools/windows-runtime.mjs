// Only take redistributable files from the selected MSVC toolchain. The
// target program, not the Node process doing the packaging, determines the ABI.
import {execFileSync} from 'node:child_process'
import {existsSync,readFileSync,readdirSync} from 'node:fs'
import path from 'node:path'

export function machine(filename) {
  const file = readFileSync(filename)
  const arch = new Map([[0x8664,'x64'],[0xaa64,'arm64'],[0x14c,'x86']]).get(file.readUInt16LE(file.readUInt32LE(60)+4))
  if (!arch) throw new Error('Unknown PE architecture for ' + filename)
  return arch
}

function redistRoots() {
  if (process.env.VCToolsRedistDir) return [process.env.VCToolsRedistDir]
  const vswhere=path.join(process.env['ProgramFiles(x86)']||process.env.ProgramFiles,
    'Microsoft Visual Studio','Installer','vswhere.exe')
  if (!existsSync(vswhere)) return []
  const installs=execFileSync(vswhere,['-products','*','-property','installationPath','-utf8'],
    {encoding:'utf8',windowsHide:true}).trim().split(/\r?\n/).filter(Boolean)
  return installs.flatMap(install=>{
    const base=path.join(install,'VC','Redist','MSVC')
    return existsSync(base) ? readdirSync(base).filter(name=>/^14\.\d+\.\d+$/.test(name))
      .map(name=>path.join(base,name)) : []
  }).sort((a,b)=>path.basename(b).localeCompare(path.basename(a),'en',{numeric:true}))
}

export function runtimeFiles(arch,roots=redistRoots()) {
  const names=['vcruntime140.dll']
  if (arch!=='x86') names.push('vcruntime140_1.dll')
  for (const root of roots) {
    const base=path.join(root,arch)
    if (!existsSync(base)) continue
    for (const name of readdirSync(base).filter(v=>/^Microsoft\.VC14\d\.CRT$/i.test(v)).sort().reverse()) {
      const files=names.map(file=>path.join(base,name,file))
      if (files.every(file=>existsSync(file)&&machine(file)===arch)) return files
    }
  }
  throw new Error('Missing MSVC redistributable for '+arch+'. Install the C++ build tools or set VCToolsRedistDir.')
}
