// Only for disposable profiles with exactly one known installation. Read
// the files the child actually wrote, never resolve a user's data by name.
import {readdirSync} from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'

export function fixtureData(home,name,kind='tools'){
  const bucket=path.join(home,'plugin-data','v1-'+name)
  const owners=readdirSync(bucket,{withFileTypes:true}).filter(e=>e.isDirectory()&&/^[a-f0-9]{64}$/.test(e.name))
  assert.equal(owners.length,1,'expected one data owner for fixture '+name)
  return path.join(bucket,owners[0].name,kind)
}

// Read the service's actual publication. Do not silently fall back to an
// upgrade fixture's original files if a service never acquired its store.
export function macroFile(home,...parts){
  return path.join(fixtureData(home,'rmt-macro-service','service'),'data','macros',...parts)
}
export function aiFile(home,...parts){
  return path.join(fixtureData(home,'rmt-ai-service','service'),'data','ai',...parts)
}
export function macroExchange(home,...parts){
  const owner=path.basename(path.dirname(fixtureData(home,'rmt-macro-service','service')))
  return path.join(home,'plugin-files','v1-rmt-macro-service',owner,...parts)
}
