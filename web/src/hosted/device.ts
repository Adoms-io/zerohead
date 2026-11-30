/**
 * The device library of zerohead Connect (connect/device/): the browser's side of the encrypted
 * channel. It is the only code in the app that touches the device key and the relay socket.
 * It is imported from where it lives, so the app and the service never drift apart.
 */
export * from "../../../connect/device/index";
export { base64UrlEncode } from "../../../connect/device/bytes";
