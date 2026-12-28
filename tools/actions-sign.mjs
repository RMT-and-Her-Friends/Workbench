// GitHub Actions entry point. Never print key material or propagate the
// repository secrets to npm, Cargo or the signing subprocesses.
import {publicKey,check} from './release-keys.mjs'
import {execFileSync} from 'node:child_process'
import {mkdtempSync,rmSync,writeFileSync} from 'node:fs'
import os from 'node:os'
import path from 'node:path'

const [mode,channel,ui]=process.argv.slice(2)
const pub=process.env.RELEASE_PUBLIC_KEY?.trim()||''
const pem=process.env.RELEASE_PRIVATE_KEY?.trim()||''
delete process.env.RELEASE_PRIVATE_KEY
delete process.env.RELEASE_PUBLIC_KEY

function main(){
  const {key,raw}=publicKey(pub)
  if(mode==='pin'){
    if(!process.env.GITHUB_ENV)throw Error('Missing runner environment file')
    writeFileSync(process.env.GITHUB_ENV,'RMT_RELEASE_PUBLIC_KEY='+raw+'\n',{flag:'a'})
    return
  }
  check(key,pem)
  if(mode==='verify')return
  if(mode!=='sign'||!['beta','stable'].includes(channel))throw Error('Expected sign beta|stable')
  process.env.RMT_RELEASE_PUBLIC_KEY=raw
  const tmp=mkdtempSync(path.join(os.tmpdir(),'rmt-sign-'))
  try{
    const file=path.join(tmp,'key.pem')
    writeFileSync(file,pem+'\n',{flag:'wx',mode:0o600})
    execFileSync(process.execPath,['tools/distribute.mjs','--input','dist/release-input',
      '--out','dist/signed','--channel',channel,'--key',file,...(ui?['--ui',ui]:[]),
      ...(process.env.RMT_PRIVATE_DRAFT?['--range','>=0.9.1, <1.0.0']:[])],{stdio:'inherit'})
    if(process.env.RMT_PRIVATE_DRAFT)
      execFileSync(process.execPath,['tools/distribute.mjs','--input','dist/release-input/bootstrap',
        '--only','workbench','--out','dist/bootstrap-signed','--channel',channel,'--key',file],{stdio:'inherit'})
  }finally{
    rmSync(tmp,{recursive:true,force:true})
  }
  execFileSync(process.execPath,['tools/release-plan.mjs','dist/signed'],{stdio:'inherit'})
  if(process.env.RMT_PRIVATE_DRAFT){
    execFileSync(process.execPath,['tools/release-plan.mjs','dist/bootstrap-signed'],{stdio:'inherit'})
    execFileSync(process.execPath,['tools/private-draft.mjs'],{stdio:'inherit'})
  }
}

try{main()}catch(error){
  console.error(error.status!=null?'Release packaging or verification failed':error.message)
  process.exitCode=1
}
