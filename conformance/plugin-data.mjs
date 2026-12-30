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
