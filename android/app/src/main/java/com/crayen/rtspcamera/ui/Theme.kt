package com.crayen.rtspcamera.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

private val Colors = darkColorScheme(
    primary = Color(0xFF8FD8C0),
    onPrimary = Color(0xFF00382B),
    primaryContainer = Color(0xFF1F5C4D),
    onPrimaryContainer = Color(0xFFC4F2E2),
    secondaryContainer = Color(0xFF2E4A42),
    onSecondaryContainer = Color(0xFFCFE9DF),
    background = Color(0xFF101413),
    onBackground = Color(0xFFE0E4E1),
    surface = Color(0xFF101413),
    onSurface = Color(0xFFE0E4E1),
    surfaceContainer = Color(0xFF1B211F),
    surfaceContainerLow = Color(0xFF171C1A),
    surfaceContainerHigh = Color(0xFF252B29),
    surfaceContainerHighest = Color(0xFF303634),
    onSurfaceVariant = Color(0xFFB5C0BB),
)

/** Always dark: a phone used as a camera should not light up the room. */
@Composable
fun AppTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = Colors) {
        Surface(color = MaterialTheme.colorScheme.background, content = content)
    }
}
