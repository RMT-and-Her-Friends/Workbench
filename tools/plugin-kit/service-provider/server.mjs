// SPDX-License-Identifier: MPL-2.0
import {readFile} from 'node:fs/promises'
import {serve} from './service.mjs'
import {activate} from './main.mjs'

const text=await readFile(new URL('./plugin.json',import.meta.url),'utf8')
const manifest=JSON.parse(text.replace(/^\uFEFF/,''))
const {provides}=manifest.extensions['local.rmt.workbench'].runtimeService
const entries=Object.entries(provides)
if(entries.length!==1)throw Error('服务模板需要声明一个服务。')
const [[name,version]]=entries
await serve(name,version,activate)
