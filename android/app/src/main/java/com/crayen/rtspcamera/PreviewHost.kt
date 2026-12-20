package com.crayen.rtspcamera

import android.view.Surface
import com.crayen.rtspcamera.media.VideoPipeline

/** Brings the screen's preview surface and the running pipeline together. */
object PreviewHost {
    private class Target(val surface: Surface, val width: Int, val height: Int)

    private var target: Target? = null
    private var pipeline: VideoPipeline? = null

    @Synchronized
    fun show(surface: Surface, width: Int, height: Int) {
        target = Target(surface, width, height)
        pipeline?.attachPreview(surface, width, height)
    }

    /** After this returns, the surface is no longer drawn to. */
    @Synchronized
    fun hide(surface: Surface) {
        if (target?.surface !== surface) return
        target = null
        pipeline?.detachPreview()
    }

    @Synchronized
    fun setPipeline(next: VideoPipeline?) {
        pipeline = next
        target?.let { next?.attachPreview(it.surface, it.width, it.height) }
    }
}
