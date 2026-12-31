import {createPrivateKey,createPublicKey,randomBytes,sign,verify} from 'node:crypto'
import {pathToFileURL} from 'node:url'

export function publicKey(pub){
  try{
    const key=pub.startsWith('-----BEGIN PUBLIC KEY-----') ?
      createPublicKey(pub) :
      createPublicKey({key:{kty:'OKP',crv:'Ed25519',x:Buffer.from(pub,'base64').toString('base64url')},format:'jwk'})
    const raw=Buffer.from(key.export({format:'jwk'}).x,'base64url').toString('base64')
    if(key.asymmetricKeyType==='ed25519'&&(pub===raw||pub.startsWith('-----BEGIN PUBLIC KEY-----')))
      return {key,raw}
  }catch{}
  throw Error('Expected RELEASE_PUBLIC_KEY as Ed25519 raw Base64 or SPKI PEM')
}

export function check(key,pem){
  let privateKey
  try{
    if(pem.startsWith('-----BEGIN PRIVATE KEY-----'))
      privateKey=createPrivateKey(pem)
  }catch{}
  if(privateKey?.asymmetricKeyType!=='ed25519')
    throw Error('Expected RELEASE_PRIVATE_KEY as unencrypted Ed25519 PKCS#8 PEM')
  const nonce=randomBytes(32)
  if(!verify(null,nonce,key,sign(null,nonce,privateKey)))throw Error('Release keys do not match')
  console.log('Ed25519 signing and verification passed')
}

// CI 和独立命令共用同一对密钥的解析与验证。
export function verifyPair(pub,pem){
  const {key,raw}=publicKey(pub)
  check(key,pem)
  return raw
}

if(process.argv[1] && pathToFileURL(process.argv[1]).href===import.meta.url){
  try{
    verifyPair(process.env.RELEASE_PUBLIC_KEY?.trim()||'',process.env.RELEASE_PRIVATE_KEY?.trim()||'')
  }catch(error){
    console.error(error.message)
    process.exitCode=1
  }
}
