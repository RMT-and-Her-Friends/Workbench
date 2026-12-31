// 仅供需要旧产品对照的隔离验收场景，不能用于发行。
import {readFileSync} from 'node:fs'
import {stagePlugins} from '../tools/stage-plugins.mjs'
const fixtures=JSON.parse(readFileSync(new URL('./previous-ai.json',import.meta.url)))
stagePlugins(process.argv.includes('--release')?'release':'debug',{fixtures,verifyPins:process.argv.includes('--verify-pins')})
