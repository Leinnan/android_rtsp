package com.crayen.rtspcamera.ui

import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import com.crayen.rtspcamera.R
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter

/** A QR code of [text], with the white margin scanners need. */
@Composable
fun QrCode(text: String, modifier: Modifier = Modifier) {
    val description = stringResource(R.string.qr_code_description)
    val matrix = remember(text) {
        QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 0, 0, mapOf(EncodeHintType.MARGIN to 3))
    }
    Canvas(modifier.semantics { contentDescription = description }) {
        drawRect(Color.White)
        val cell = size.minDimension / matrix.width
        for (y in 0 until matrix.height) {
            var x = 0
            while (x < matrix.width) {
                if (!matrix[x, y]) {
                    x++
                    continue
                }
                val start = x
                while (x < matrix.width && matrix[x, y]) x++
                // Slightly larger, so no seams show between rows/cells.
                drawRect(
                    Color.Black,
                    Offset(start * cell, y * cell),
                    Size((x - start) * cell + 0.5f, cell + 0.5f),
                )
            }
        }
    }
}
