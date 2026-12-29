// Offline release signing. The private key is read locally and never included
// in the envelope. The signature covers both the format marker and payload.
import {createPrivateKey, createPublicKey, sign} from 'node:crypto'
import {lstatSync, readFileSync, readdirSync, writeFileSync} from 'node:fs'
import path from 'node:path'

const MiB = 1024 * 1024
const decoder = new TextDecoder('utf-8', {fatal:true, ignoreBOM:true})
const usage = `Usage:
  node tools/sign-release.mjs public <key.pem>
  node tools/sign-release.mjs ui <ui-directory> <version> <host-range> <key.pem> <output.rmtui>
  node tools/sign-release.mjs plugin <input.zip> <key.pem> <output.rmtplugin>`

function privateKey(file) {
  // A single '-' accepts the PKCS#8 key via a private pipe for local packaging.
  const key = createPrivateKey(readFileSync(file==='-'?0:file))
  if (key.asymmetricKeyType !== 'ed25519') throw new Error('Expected an Ed25519 private key')
  return key
}

function input(file, limit) {
  const info = lstatSync(file)
  if (!info.isFile() || info.nlink !== 1 || !info.size || info.size > limit) {
    throw new Error('Expected a nonempty, size-limited regular file: ' + file)
  }
  return readFileSync(file)
}

function ui(directory, version, host) {
  if (!/^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/.test(version) ||
      version.length > 100 || !host.trim() || host.length > 128) throw new Error(usage)
  const files = []
  let remaining = 16 * MiB
  function walk(dir, prefix) {
    if (!lstatSync(dir).isDirectory()) throw new Error('Expected a regular directory: ' + dir)
    for (const name of readdirSync(dir).sort()) {
      const asset = prefix + name
      const file = path.join(dir, name)
      if (asset.length > 192 || !/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(name)) {
        throw new Error('Invalid asset name: ' + asset)
      }
      if (lstatSync(file).isDirectory()) {
        walk(file, asset + '/')
        continue
      }
      if (files.length >= 512 || (asset !== 'index.html' && !/\.(?:m?js|css)$/.test(name))) {
        throw new Error('Unexpected UI file or too many files: ' + asset)
      }
      const bytes = input(file, Math.min(remaining, 2 * MiB))
      remaining -= bytes.length
      const text = decoder.decode(bytes)
      if (!text.trim() || text.includes('\0') || /-----BEGIN [^-]*PRIVATE KEY-----/.test(text)) {
        throw new Error('Invalid UI content: ' + asset)
      }
      files.push({path:asset, text})
    }
  }
  walk(directory, '')
  if (!files.some(file=>file.path==='index.html')&&path.basename(path.resolve(directory))==='ui') {
    for(const name of ['index.html','shell.js']){
      const bytes=input(path.resolve(directory,'../packs/workbench',name),Math.min(remaining,2*MiB))
      remaining-=bytes.length
      files.push({path:name,text:decoder.decode(bytes)})
    }
  }
  const index = files.find(file => file.path === 'index.html')
  let script = false
  const references = /<(script|link)\b[^>]*?\s(?:src|href)\s*=\s*["']([^"']+)["']/gi
  for (const [, tag, ref] of (index?.text || '').matchAll(references)) {
    const asset = ref.replace(/^\.\//, '')
    const js = tag.toLowerCase() === 'script'
    if (!files.some(file => file.path === asset) || !(js ? /\.m?js$/ : /\.css$/).test(asset)) {
      throw new Error('Missing or invalid UI entry asset: ' + asset)
    }
    script ||= js
  }
  if (!script) throw new Error('Missing index.html or script entry')
  // API 3 requires scoped policies and host-owned conversation history.
  return Buffer.from(JSON.stringify({version, host, api:3, files}))
}

function release(marker, payload, key, output, ext, limit) {
  if (!output.endsWith(ext) || payload.length + marker.length + 64 > limit) {
    throw new Error('Invalid output extension or oversized ' + ext + ' package')
  }
  const message = Buffer.concat([Buffer.from(marker), payload])
  const signature = sign(null, message, privateKey(key))
  writeFileSync(output, Buffer.concat([message, signature]), {flag:'wx'})
}

function main([kind,...args]) {
  if (kind === 'public' && args.length === 1) {
    const {x} = createPublicKey(privateKey(args[0])).export({format:'jwk'})
    console.log(Buffer.from(x, 'base64url').toString('base64'))
  } else if (kind === 'ui' && args.length === 5) {
    const [dir, version, host, key, output] = args
    release('RMTUI1\n', ui(dir,version,host), key, output, '.rmtui', 16 * MiB)
  } else if (kind === 'plugin' && args.length === 3) {
    const [file, key, output] = args
    const bytes = input(file, 128 * MiB)
    if (bytes.length < 4 || bytes.readUInt32LE(0) !== 0x04034b50) throw new Error('Expected a plugin ZIP')
    release('RMTPLUGIN1\n', bytes, key, output, '.rmtplugin', 128 * MiB)
  } else throw new Error(usage)
}
try {
  main(process.argv.slice(2))
} catch (error) {
  console.error(error.message)
  process.exitCode = 1
}
