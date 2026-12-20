package com.blent

/** Independent BLCAM008 golden bytes shared by transport test peers. */
internal object CameraTuningFixture {
    val geometry = CameraGeometry(CameraSize(1280, 720), CameraSize(1280, 720))
    val capabilities = CameraTuningCapabilities(0, 0, 0, 1, false, 1, 1)
    val command = byteArrayOf(0,0,0,0,0,0,0,1, 0,0, 0,0,0, 11,-72, 3,-24, 1)
    fun greeting(token: String) = "BLCAM008".toByteArray() + token.toByteArray() + byteArrayOf(0,0) +
        byteArrayOf(0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,0,1,1,0) + byteArrayOf(5,0,2,-48,5,0,2,-48,7) + "fixture".toByteArray() + byteArrayOf(11,-72,30)
    fun ack(sequence: Long) = okio.Buffer().writeLong(sequence).write(command)
    fun reply(output: java.io.OutputStream, sequence: Long) {
        java.io.DataOutputStream(output).writeLong(sequence)
        output.write(command)
    }
}
