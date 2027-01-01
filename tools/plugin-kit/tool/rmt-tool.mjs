// SPDX-License-Identifier: MPL-2.0
import {servePlugin} from './plugin.mjs'
import {activate} from './main.mjs'

await servePlugin(import.meta.url,activate)
