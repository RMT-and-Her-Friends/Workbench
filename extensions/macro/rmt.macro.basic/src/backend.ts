import process from 'node:process'
import { Extension, RpcError, type JsonObject, type JsonValue } from '@rmt/workbench-sdk'

const PACKAGE = 'rmt.macro.basic'

function inputText(params: JsonObject): string {
  const args = params.args
  if (args === null || typeof args !== 'object' || Array.isArray(args)) throw new RpcError('invalid')
  const input = args.input
  if (typeof input !== 'string') throw new RpcError('invalid')
  return input
}

function output(text: string): JsonValue {
  return { output: text }
}

const extension = new Extension()
  .command(`${PACKAGE}.uppercase`, async (_ctx, params) => output(inputText(params).toLocaleUpperCase()))
  .command(`${PACKAGE}.lowercase`, async (_ctx, params) => output(inputText(params).toLocaleLowerCase()))
  .command(`${PACKAGE}.trim`, async (_ctx, params) => output(inputText(params).trim()))
  .command(`${PACKAGE}.reverse`, async (_ctx, params) => output(Array.from(inputText(params)).reverse().join('')))
  .command(`${PACKAGE}.collapse`, async (_ctx, params) => output(inputText(params).replace(/\s+/gu, ' ').trim()))

extension.run().catch(error => {
  console.error('[rmt.macro.basic]', error instanceof Error ? error.message : String(error))
  process.exitCode = 1
})
