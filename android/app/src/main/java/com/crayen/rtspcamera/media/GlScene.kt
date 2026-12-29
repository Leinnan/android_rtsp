package com.crayen.rtspcamera.media

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLDisplay
import android.opengl.EGLExt
import android.opengl.EGLSurface
import android.opengl.GLES11Ext
import android.opengl.GLES20
import android.opengl.Matrix
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** An EGL context that can draw to encoder and screen surfaces. Use it on one thread. */
class Egl {
    private val display: EGLDisplay = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
    private val config: EGLConfig
    private val context: EGLContext
    private var currentSurface: EGLSurface = EGL14.EGL_NO_SURFACE

    init {
        val version = IntArray(2)
        check(EGL14.eglInitialize(display, version, 0, version, 1)) { "eglInitialize failed" }
        val attributes = intArrayOf(
            EGL14.EGL_RED_SIZE, 8,
            EGL14.EGL_GREEN_SIZE, 8,
            EGL14.EGL_BLUE_SIZE, 8,
            EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT,
            EGLExt.EGL_RECORDABLE_ANDROID, 1,
            EGL14.EGL_NONE,
        )
        val configs = arrayOfNulls<EGLConfig>(1)
        val count = IntArray(1)
        EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, count, 0)
        config = checkNotNull(configs[0]) { "no EGL configuration for recording" }
        context = EGL14.eglCreateContext(
            display,
            config,
            EGL14.EGL_NO_CONTEXT,
            intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE),
            0,
        )
        check(context != EGL14.EGL_NO_CONTEXT) { "eglCreateContext failed" }
    }

    /** Null when the surface is already gone. */
    fun createSurface(surface: Surface): EGLSurface? = runCatching {
        EGL14.eglCreateWindowSurface(display, config, surface, intArrayOf(EGL14.EGL_NONE), 0)
    }.getOrNull()?.takeIf { it != EGL14.EGL_NO_SURFACE }

    fun makeCurrent(surface: EGLSurface): Boolean {
        if (surface === currentSurface) return true
        val ok = EGL14.eglMakeCurrent(display, surface, surface, context)
        currentSurface = if (ok) surface else EGL14.EGL_NO_SURFACE
        return ok
    }

    /** Lets a slow screen drop frames instead of holding up the encoder. */
    fun dontWaitForScreen() {
        EGL14.eglSwapInterval(display, 0)
    }

    fun setPresentationTime(surface: EGLSurface, nanoseconds: Long) {
        EGLExt.eglPresentationTimeANDROID(display, surface, nanoseconds)
    }

    fun swap(surface: EGLSurface): Boolean = EGL14.eglSwapBuffers(display, surface)

    fun destroySurface(surface: EGLSurface) {
        if (surface === currentSurface) currentSurface = EGL14.EGL_NO_SURFACE
        EGL14.eglDestroySurface(display, surface)
    }

    fun release() {
        currentSurface = EGL14.EGL_NO_SURFACE
        EGL14.eglMakeCurrent(
            display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT,
        )
        EGL14.eglDestroyContext(display, context)
        EGL14.eglReleaseThread()
    }
}

/** Draws the camera's picture upright, filling the target. */
class CameraTexture {
    var texture: Int
        private set
    private val program: Int
    private val transformLocation: Int
    private val positionLocation: Int
    private val fromCamera = FloatArray(16)
    private val placement = FloatArray(16)
    private val transform = FloatArray(16)
    private val corners = ByteBuffer.allocateDirect(32).order(ByteOrder.nativeOrder())
        .asFloatBuffer().apply {
            put(floatArrayOf(0f, 0f, 1f, 0f, 0f, 1f, 1f, 1f))
            position(0)
        }
    private var snapshotFbo = 0
    private var snapshotTexture = 0
    private var snapshotWidth = 0
    private var snapshotHeight = 0

    init {
        texture = createExternalTexture()
        val ids = IntArray(1)
        program = GLES20.glCreateProgram()
        val vertexShader = shader(GLES20.GL_VERTEX_SHADER, VERTEX)
        val fragmentShader = shader(GLES20.GL_FRAGMENT_SHADER, FRAGMENT)
        GLES20.glAttachShader(program, vertexShader)
        GLES20.glAttachShader(program, fragmentShader)
        GLES20.glLinkProgram(program)
        GLES20.glDeleteShader(vertexShader)
        GLES20.glDeleteShader(fragmentShader)
        GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, ids, 0)
        check(ids[0] != 0) { GLES20.glGetProgramInfoLog(program) }
        transformLocation = GLES20.glGetUniformLocation(program, "transform")
        positionLocation = GLES20.glGetAttribLocation(program, "corner")
    }

    /** Replaces the camera texture without recompiling shaders or freeing the snapshot FBO. */
    fun rebindExternalTexture(): Int {
        GLES20.glDeleteTextures(1, intArrayOf(texture), 0)
        texture = createExternalTexture()
        return texture
    }

    private fun createExternalTexture(): Int {
        val ids = IntArray(1)
        GLES20.glGenTextures(1, ids, 0)
        val id = ids[0]
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, id)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE)
        GLES20.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE)
        return id
    }

    private fun shader(type: Int, source: String): Int {
        val shader = GLES20.glCreateShader(type)
        GLES20.glShaderSource(shader, source)
        GLES20.glCompileShader(shader)
        val status = IntArray(1)
        GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, status, 0)
        check(status[0] != 0) { GLES20.glGetShaderInfoLog(shader) }
        return shader
    }

    /** Takes over the newest camera picture. */
    fun update(source: SurfaceTexture) {
        source.updateTexImage()
        source.getTransformMatrix(fromCamera)
    }

    /**
     * Chooses how later pictures are placed.
     *
     * The camera delivers pictures that are upright while the phone is held in
     * portrait; [rotation] turns them for the way it is really held. The front
     * camera's pictures come mirrored, which [mirrored] undoes. What does not
     * fit the [targetAspect] (width / height) is cut off; [uprightAspect] is
     * the camera picture's own, in portrait.
     */
    fun place(rotation: Int, mirrored: Boolean, uprightAspect: Float, targetAspect: Float) {
        val sideways = rotation % 180 != 0
        val aspect = if (sideways) 1 / uprightAspect else uprightAspect
        val visibleWidth = minOf(1f, targetAspect / aspect)
        val visibleHeight = minOf(1f, aspect / targetAspect)
        Matrix.setIdentityM(placement, 0)
        Matrix.translateM(placement, 0, 0.5f, 0.5f, 0f)
        if (mirrored) Matrix.scaleM(placement, 0, -1f, 1f, 1f)
        // This maps places in the result to the camera picture, so it turns the
        // other way; the front camera faces back, which reverses it again.
        val angle = if (mirrored) rotation else -rotation
        Matrix.rotateM(placement, 0, angle.toFloat(), 0f, 0f, 1f)
        Matrix.scaleM(placement, 0, visibleWidth, visibleHeight, 1f)
        Matrix.translateM(placement, 0, -0.5f, -0.5f, 0f)
    }

    /** Draws to the current target. [topDown] suits `glReadPixels`, which reads from the bottom. */
    fun draw(width: Int, height: Int, topDown: Boolean = false) {
        Matrix.multiplyMM(transform, 0, fromCamera, 0, placement, 0)
        if (topDown) {
            Matrix.translateM(transform, 0, 0f, 1f, 0f)
            Matrix.scaleM(transform, 0, 1f, -1f, 1f)
        }
        GLES20.glViewport(0, 0, width, height)
        GLES20.glUseProgram(program)
        GLES20.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, texture)
        GLES20.glUniformMatrix4fv(transformLocation, 1, false, transform, 0)
        GLES20.glEnableVertexAttribArray(positionLocation)
        GLES20.glVertexAttribPointer(positionLocation, 2, GLES20.GL_FLOAT, false, 0, corners)
        GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, 0, 4)
    }

    /** Draws the picture off screen and fills [pixels] with RGBA bytes, top row first. */
    fun readPixels(width: Int, height: Int, pixels: ByteBuffer) {
        if (snapshotFbo == 0 || snapshotWidth != width || snapshotHeight != height) {
            releaseSnapshotBuffers()
            val ids = IntArray(2)
            GLES20.glGenFramebuffers(1, ids, 0)
            GLES20.glGenTextures(1, ids, 1)
            snapshotFbo = ids[0]
            snapshotTexture = ids[1]
            snapshotWidth = width
            snapshotHeight = height
            GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, snapshotTexture)
            GLES20.glTexImage2D(
                GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, width, height, 0,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null,
            )
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, snapshotFbo)
            GLES20.glFramebufferTexture2D(
                GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0,
                GLES20.GL_TEXTURE_2D, snapshotTexture, 0,
            )
            val status = GLES20.glCheckFramebufferStatus(GLES20.GL_FRAMEBUFFER)
            if (status != GLES20.GL_FRAMEBUFFER_COMPLETE) {
                GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0)
                releaseSnapshotBuffers()
                error("snapshot framebuffer incomplete ($status)")
            }
        } else {
            GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, snapshotFbo)
        }
        draw(width, height, topDown = true)
        pixels.clear()
        GLES20.glReadPixels(
            0, 0, width, height, GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, pixels,
        )
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0)
        pixels.rewind()
    }

    private fun releaseSnapshotBuffers() {
        if (snapshotFbo != 0) {
            GLES20.glDeleteFramebuffers(1, intArrayOf(snapshotFbo), 0)
            snapshotFbo = 0
        }
        if (snapshotTexture != 0) {
            GLES20.glDeleteTextures(1, intArrayOf(snapshotTexture), 0)
            snapshotTexture = 0
        }
        snapshotWidth = 0
        snapshotHeight = 0
    }

    fun release() {
        releaseSnapshotBuffers()
        GLES20.glDeleteProgram(program)
        GLES20.glDeleteTextures(1, intArrayOf(texture), 0)
    }

    private companion object {
        const val VERTEX = """
            uniform mat4 transform;
            attribute vec2 corner;
            varying vec2 texturePosition;
            void main() {
                gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
                texturePosition = (transform * vec4(corner, 0.0, 1.0)).xy;
            }
        """
        const val FRAGMENT = """
            #extension GL_OES_EGL_image_external : require
            precision mediump float;
            varying vec2 texturePosition;
            uniform samplerExternalOES picture;
            void main() {
                gl_FragColor = texture2D(picture, texturePosition);
            }
        """
    }
}
