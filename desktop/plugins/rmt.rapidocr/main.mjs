// Windows x64 ABI used by RMT Plugins/RapidOcr/RapidOcr.ahk (RapidAI / thqby).
import {readFileSync} from 'node:fs'
import {join} from 'node:path'
import * as ffi from 'node:ffi'

const ptr = 'pointer'
function recognize(png) {
  if (!png.length || png.length > 70000000) throw Error('图片为空或过大')
  const wide = s => Buffer.from(s + '\0', 'utf16le')
  const model = name => wide(join(import.meta.dirname, 'models', name))
  const {lib, functions: ocr} = ffi.dlopen(join(import.meta.dirname, 'RapidOcrOnnx.dll'), {
    OcrInit: {arguments: ['buffer', 'buffer', 'buffer', 'buffer', 'int32'], return: ptr},
    OcrGetLastError: {arguments: [ptr], return: ptr},
    OcrDetectBinary: {arguments: [ptr, 'buffer', 'uint64', ptr, ptr, ptr], return: 'int32'},
    OcrDestroy: {arguments: [ptr], return: 'void'}
  })
  let handle, callback, text
  function check() {
    const error = ocr.OcrGetLastError(handle)
    if (error && ffi.toString(error)) throw Error(ffi.toString(error))
  }
  try {
    handle = ocr.OcrInit(model('ch_PP-OCRv6_det.onnx'), wide(''), model('ch_PP-OCRv6_rec.onnx'),
      model('ppocrv6_tiny_dict.txt'), 2)
    if (!handle) throw Error('模型初始化失败')
    check()
    callback = lib.registerCallback({arguments: [ptr, ptr, ptr], return: 'void'},
      (_, address) => {text = address ? ffi.toString(address) : ''})
    const ok = ocr.OcrDetectBinary(handle, png, BigInt(png.length), 0n, callback, 0n)
    if (!ok || text === undefined) {
      check()
      throw Error('RapidOCR 未返回识别结果')
    }
    return text.trim()
  } finally {
    if (callback) lib.unregisterCallback(callback)
    if (handle) ocr.OcrDestroy(handle)
    lib.close()
  }
}

try {
  if (process.argv[2] !== 'recognize') throw Error('未知指令')
  process.stdout.write(JSON.stringify({value: recognize(readFileSync(0))})+'\n')
} catch (error) {
  process.stdout.write(JSON.stringify({error: String(error.message)})+'\n')
  process.exitCode = 1
}
