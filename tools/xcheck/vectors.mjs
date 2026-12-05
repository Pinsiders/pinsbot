// Cross-check vectors for crates/popdex, computed with viem.
// The 0x7f encoder below is PopDEX's own sample code (docs: Web3 RPC Send Transaction).
// The key is Hardhat's public test key #0: it holds nothing and is safe to publish.
import { writeFileSync } from 'node:fs';
import { encodeFunctionData, hashTypedData, hexToBigInt, keccak256, parseAbi, parseUnits, stringToHex, toRlp, zeroAddress } from 'viem';
import { privateKeyToAccount } from 'viem/accounts';

const KEY = '0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80';
const account = privateKeyToAccount(KEY);
const DELEGATOR = '0x70997970C51812dc3A010C7d01b50e0d17dc79C8';
const ORDER = '0x0000000000000000000000000000000000001000';
const ACCOUNT = '0x0000000000000000000000000000000000001008';

const abi = parseAbi([
  'struct BatchPlaceOrderItem { bytes32 clientOrderId; bytes32 orderParams; uint256 price; uint256 qty; uint256 slippage; address builder; uint256 builderFeeRate; }',
  'struct OptionalCategory { bool isSome; uint8 value; }',
  'struct OptionalOrderCategory { bool isSome; uint8 value; }',
  'struct OptionalBool { bool isSome; bool value; }',
  'struct UpdateLeverageRequest { uint8 newLeverage; uint16 symbolId; address tokenAddress; uint8 category; }',
  'function placeOrder(address account, bytes32 clientOrderId, uint16 symbolId, bytes32 orderParams, uint256 price, uint256 qty, uint256 slippage, address builder, uint256 builderFeeRate) returns (bool)',
  'function batchPlaceOrders(address account, uint8 category, uint16 symbolId, BatchPlaceOrderItem[] items) returns (bool)',
  'function batchCancelOrders(address account, uint16 symbolId, uint128[] orderIds, bytes32[] clientOrderIds) returns (bool)',
  'function cancelAllOrders(address account, uint16 symbolId, OptionalCategory category, OptionalOrderCategory orderCategory, OptionalBool isFullPositionTpsl) returns (bool)',
  'function updateLeverage(address account, UpdateLeverageRequest request) returns (bool)',
  'function approveAgent(address agent, address delegator, bytes32 name, uint64 expiresAt, uint64 initialNonce, bool isGlobal)',
  'function revokeAgent(address agent)',
  'function bind(bytes8 code)',
  'event OrderCreate(address indexed account, uint16 indexed symbol, uint128 orderId, bytes32 clientOid, int256 price, int256 qty, int256 borrowAmount, uint8 status, bool succeeded, uint32 code)',
]);

const cloid = (s) => stringToHex(s, { size: 32 });
const op = (bytes) => '0x' + bytes.map((b) => b.toString(16).padStart(2, '0')).join('') + '00'.repeat(32 - bytes.length);
const POST_ONLY_BUY = op([2, 0, 0, 4]);
const POST_ONLY_SELL = op([2, 0, 1, 4]);
// market orders: time in force Default (0), as PopDEX's own app sends them
const REDUCE_MKT_SELL = op([2, 1, 1, 0, 0, 0, 1, 0, 0, 2]);
const MKT_BUY = op([2, 1, 0, 0, 0, 0, 0, 0, 0, 2]);

const calldata = {
  batch_place: encodeFunctionData({ abi, functionName: 'batchPlaceOrders', args: [DELEGATOR, 2, 20000, [
    { clientOrderId: cloid('pm-1-1'), orderParams: POST_ONLY_BUY, price: parseUnits('61414', 18), qty: parseUnits('0.0004', 18), slippage: 0n, builder: zeroAddress, builderFeeRate: 0n },
    { clientOrderId: cloid('pm-1-2'), orderParams: POST_ONLY_SELL, price: parseUnits('61416', 18), qty: parseUnits('0.0004', 18), slippage: 0n, builder: zeroAddress, builderFeeRate: 0n },
  ]] }),
  batch_cancel: encodeFunctionData({ abi, functionName: 'batchCancelOrders', args: [DELEGATOR, 20000, [], [cloid('pm-1-1'), cloid('pm-1-2')]] }),
  cancel_all: encodeFunctionData({ abi, functionName: 'cancelAllOrders', args: [DELEGATOR, 0, { isSome: true, value: 2 }, { isSome: false, value: 0 }, { isSome: false, value: false }] }),
  reduce_only: encodeFunctionData({ abi, functionName: 'placeOrder', args: [DELEGATOR, cloid('pm-1-exit'), 20001, REDUCE_MKT_SELL, 0n, parseUnits('0.015', 18), parseUnits('0.01', 18), zeroAddress, 0n] }),
  market_buy: encodeFunctionData({ abi, functionName: 'placeOrder', args: [DELEGATOR, cloid('pm-7-m1'), 20001, MKT_BUY, 0n, parseUnits('0.032', 18), parseUnits('0.01', 18), zeroAddress, 0n] }),
  update_leverage: encodeFunctionData({ abi, functionName: 'updateLeverage', args: [DELEGATOR, { newLeverage: 3, symbolId: 20000, tokenAddress: zeroAddress, category: 2 }] }),
  approve_agent: encodeFunctionData({ abi, functionName: 'approveAgent', args: [account.address, DELEGATOR, stringToHex('PINMAKER', { size: 32 }), 1798000000000n, 1795500000000n, false] }),
  revoke_agent: encodeFunctionData({ abi, functionName: 'revokeAgent', args: [account.address] }),
  bind_referral: encodeFunctionData({ abi, functionName: 'bind', args: [stringToHex('PINSIDER', { size: 8 })] }),
};

// Agent-signed legacy transaction, as PopDEX's sendTx helper builds it.
const legacy = { chainId: 2184, nonce: 1795500000123, to: ORDER, data: calldata.batch_place, value: 0n, gas: 3000000n, gasPrice: 1n };
const legacyRaw = await account.signTransaction({ type: 'legacy', ...legacy });

// Wallet-signed EIP-712 0x7f transaction: PopDEX's sample encoder, verbatim in logic.
const types = {
  EIP712Domain: [
    { name: 'name', type: 'string' }, { name: 'version', type: 'string' },
    { name: 'chainId', type: 'uint256' }, { name: 'verifyingContract', type: 'address' },
  ],
  UserAction: [
    { name: 'targetChainId', type: 'uint64' }, { name: 'to', type: 'address' },
    { name: 'nonce', type: 'uint64' }, { name: 'gasLimit', type: 'uint64' }, { name: 'data', type: 'bytes' },
  ],
};
const rlpInt = (n) => { const v = BigInt(n); if (v === 0n) return '0x'; const h = v.toString(16); return h.length % 2 ? `0x0${h}` : `0x${h}`; };
const e712 = { targetChainId: 2184, signatureChainId: 1, nonce: 7, to: ACCOUNT, data: calldata.approve_agent };
const domain = { name: 'PopDEX User Transaction', version: '1', chainId: BigInt(e712.signatureChainId), verifyingContract: zeroAddress };
const message = { targetChainId: BigInt(e712.targetChainId), to: e712.to, nonce: BigInt(e712.nonce), gasLimit: 21000n, data: e712.data };
const signature = await account.signTypedData({ domain, types, primaryType: 'UserAction', message });
const r = hexToBigInt(`0x${signature.slice(2, 66)}`);
const s = hexToBigInt(`0x${signature.slice(66, 130)}`);
const v = parseInt(signature.slice(130, 132), 16);
const yParity = v >= 27 ? v - 27 : v;
const rlp = toRlp([rlpInt(e712.targetChainId), rlpInt(e712.signatureChainId), rlpInt(e712.nonce), rlpInt(21000), e712.to, e712.data, rlpInt(yParity), rlpInt(r), rlpInt(s)]);
const raw7f = `0x7f${rlp.slice(2)}`;

writeFileSync(new URL('../../crates/popdex/tests/fixtures/viem_vectors.json', import.meta.url), JSON.stringify({
  key: KEY, agent: account.address, delegator: DELEGATOR, calldata,
  legacy: { ...legacy, gas: legacy.gas.toString(), gasPrice: legacy.gasPrice.toString(), value: '0', raw: legacyRaw },
  eip712: { ...e712, gasLimit: 21000, signing_hash: hashTypedData({ domain, types, primaryType: 'UserAction', message }), signature, raw: raw7f, tx_hash: keccak256(raw7f) },
}, null, 1));
console.log('wrote viem_vectors.json for agent', account.address);
