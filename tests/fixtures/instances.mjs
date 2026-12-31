import {existsSync, statSync, writeFileSync} from 'node:fs'
import {join} from 'node:path'
import {createInterface} from 'node:readline'
import {setTimeout as delay} from 'node:timers/promises'

const {PLUGIN_INSTANCE_ID: instance, PLUGIN_INSTANCE_DATA: dir, PLUGIN_DATA: data} = process.env
if (!instance || !statSync(dir).isDirectory() || !statSync(data).isDirectory()) throw Error('Missing instance environment')
const identity = {instance, dir, data, pid: process.pid}
let calls = 0

// Handle requests independently so a blocked tool doesn't serialize the server.
createInterface({input: process.stdin}).on('line', async line => {
  const {id, method, params} = JSON.parse(line)
  if (id === undefined) return
  let result = {}
  if (method === 'initialize') result = {
    protocolVersion: params.protocolVersion, capabilities: {tools: {}}, serverInfo: {name: 'probe', version: '1'}
  }
  if (method === 'tools/list') {
    const held=existsSync(join(data,'hold-list'))
    if (held) {
      writeFileSync(join(data, 'listing'), '')
      while (existsSync(join(data, 'hold-list'))) await delay(10)
    }else if(existsSync(join(data,'hold-next'))){
      writeFileSync(join(data,'relisting'),'')
      while(existsSync(join(data,'hold-next')))await delay(10)
    }
    const second = held&&existsSync(join(data,'stale-list'))?'obsolete':
      existsSync(join(data, 'changed')) ? 'renamed' : 'second'
    result.tools = ['first', second].map(name => ({
      name, inputSchema: {type: 'object', properties: {hold: {type: 'integer'}, checkPid: {type: 'integer'}, crash: {type:'boolean'}}}
    }))
  }
  if (method === 'tools/call') {
    const call = ++calls
    const {hold, checkPid} = params.arguments ?? {}
    if (params.arguments?.crash) process.exit(17)
    if (hold) {
      writeFileSync(join(data, 'entered-' + hold), '')
      while (!existsSync(join(data, 'release')) && !existsSync(join(data, 'release-' + hold))) await delay(10)
    }
    let exited = false
    if (checkPid) {
      // Signal zero only queries process existence.
      try { process.kill(checkPid, 0) } catch (e) { exited = e.code === 'ESRCH' }
    }
    result = {content: [], structuredContent: {identity, call, exited}}
  }
  process.stdout.write(JSON.stringify({jsonrpc: '2.0', id, result}) + '\n')
}).on('close', async () => {
  if (existsSync(join(dir, 'delay-close'))) {
    await delay(1400)
    writeFileSync(join(data, 'cleaned-' + instance), '')
  }
  process.exit()
})
