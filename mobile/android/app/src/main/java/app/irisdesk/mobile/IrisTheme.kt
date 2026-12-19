package app.irisdesk.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

internal object IrisColors {
    val LightBg = Color(0xFFFEF7FF)
    val Primary = Color(0xFF6750A4)
    val Lavender = Color(0xFFEADDFF)
    val Periwinkle = Color(0xFFE4ECFF)
    val PetalBlush = Color(0xFFFFDFEB)
    val DarkSurface = Color(0xFF141218)
    val DarkCard = Color(0xFF1D1A24)
    val StageScrim = Color(0xD9141218)
    val ToolbarBg = Color(0xE01C1924)
    val ToolbarBorder = Color(0x33EADDFF)
    val ControlMint = Color(0xFF8CE0B0)
    val ViewOnlyAmber = Color(0xFFFFC98B)
    val SoftDanger = Color(0xFFFFB4AB)
}

private val LightColors =
    lightColorScheme(
        primary = IrisColors.Primary,
        onPrimary = Color.White,
        primaryContainer = IrisColors.Lavender,
        onPrimaryContainer = Color(0xFF21005D),
        secondary = Color(0xFF535D82),
        onSecondary = Color.White,
        secondaryContainer = IrisColors.Periwinkle,
        onSecondaryContainer = Color(0xFF151C39),
        tertiary = Color(0xFF834C67),
        onTertiary = Color.White,
        tertiaryContainer = IrisColors.PetalBlush,
        onTertiaryContainer = Color(0xFF340B21),
        background = IrisColors.LightBg,
        onBackground = Color(0xFF1D1B20),
        surface = IrisColors.LightBg,
        onSurface = Color(0xFF1D1B20),
        surfaceVariant = Color(0xFFEEE6F6),
        onSurfaceVariant = Color(0xFF49454F),
        surfaceContainerLowest = Color.White,
        surfaceContainerLow = Color(0xFFF8F2FC),
        surfaceContainer = Color(0xFFF2ECF8),
        surfaceContainerHigh = Color(0xFFECE5F4),
        outline = Color(0xFF7B7485),
        outlineVariant = Color(0xFFD2C8DD),
        error = Color(0xFFB3261E),
        onError = Color.White,
        errorContainer = Color(0xFFF9DEDC),
        onErrorContainer = Color(0xFF410E0B),
    )

private val DarkColors =
    darkColorScheme(
        primary = Color(0xFFD0BCFF),
        onPrimary = Color(0xFF381E72),
        primaryContainer = Color(0xFF4F378B),
        onPrimaryContainer = IrisColors.Lavender,
        secondary = Color(0xFFBDC6EE),
        onSecondary = Color(0xFF273051),
        secondaryContainer = Color(0xFF384266),
        onSecondaryContainer = IrisColors.Periwinkle,
        tertiary = Color(0xFFF6B7D5),
        onTertiary = Color(0xFF4E1F38),
        tertiaryContainer = Color(0xFF68354F),
        onTertiaryContainer = IrisColors.PetalBlush,
        background = IrisColors.DarkSurface,
        onBackground = Color(0xFFE6E0E9),
        surface = IrisColors.DarkSurface,
        onSurface = Color(0xFFE6E0E9),
        surfaceVariant = Color(0xFF2B2734),
        onSurfaceVariant = Color(0xFFCAC4D0),
        surfaceContainerLowest = Color(0xFF0F0D13),
        surfaceContainerLow = Color(0xFF1B1821),
        surfaceContainer = IrisColors.DarkCard,
        surfaceContainerHigh = Color(0xFF272330),
        outline = Color(0xFF938F99),
        outlineVariant = Color(0xFF49454F),
        error = IrisColors.SoftDanger,
        onError = Color(0xFF690005),
        errorContainer = Color(0xFF93000A),
        onErrorContainer = Color(0xFFFFDAD6),
    )

private val IrisTypography =
    Typography(
        headlineMedium =
            TextStyle(
                fontSize = 26.sp,
                lineHeight = 32.sp,
                fontWeight = FontWeight.SemiBold,
                letterSpacing = (-0.3).sp,
            ),
        titleLarge =
            TextStyle(fontSize = 20.sp, lineHeight = 26.sp, fontWeight = FontWeight.SemiBold),
        titleMedium =
            TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.Medium),
        bodyLarge = TextStyle(fontSize = 15.sp, lineHeight = 22.sp, fontWeight = FontWeight.Normal),
        bodyMedium =
            TextStyle(fontSize = 13.5.sp, lineHeight = 20.sp, fontWeight = FontWeight.Normal),
        labelLarge =
            TextStyle(fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium),
        labelMedium =
            TextStyle(fontSize = 12.sp, lineHeight = 16.sp, fontWeight = FontWeight.Medium),
    )

@Composable
internal fun IrisDeskTheme(content: @Composable () -> Unit) {
    val colors = if (isSystemInDarkTheme()) DarkColors else LightColors
    MaterialTheme(colorScheme = colors, typography = IrisTypography, content = content)
}

@Composable
internal fun IrisEmblem(modifier: Modifier = Modifier, onDark: Boolean = false) {
    val frame = if (onDark) Color(0xFFD0BCFF) else IrisColors.Primary
    val screen = if (onDark) IrisColors.DarkCard else IrisColors.LightBg
    val petalMain = if (onDark) Color(0xFFEADDFF) else IrisColors.Primary
    val petalSoft = if (onDark) Color(0xFFA78FE8) else Color(0xFF8B73C7)
    val petalBlush = if (onDark) Color(0xFFF6B7D5) else IrisColors.PetalBlush
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        val s = minOf(w, h)
        val ox = (w - s) / 2f
        val oy = (h - s) / 2f
        drawRoundRect(
            color = frame,
            topLeft = Offset(ox + s * 0.08f, oy + s * 0.12f),
            size = Size(s * 0.84f, s * 0.58f),
            cornerRadius = CornerRadius(s * 0.13f),
        )
        drawRoundRect(
            color = screen,
            topLeft = Offset(ox + s * 0.145f, oy + s * 0.185f),
            size = Size(s * 0.71f, s * 0.45f),
            cornerRadius = CornerRadius(s * 0.08f),
        )
        drawRect(
            color = frame,
            topLeft = Offset(ox + s * 0.45f, oy + s * 0.70f),
            size = Size(s * 0.10f, s * 0.09f),
        )
        drawRoundRect(
            color = frame,
            topLeft = Offset(ox + s * 0.30f, oy + s * 0.785f),
            size = Size(s * 0.40f, s * 0.065f),
            cornerRadius = CornerRadius(s * 0.032f),
        )
        val cx = ox + s * 0.5f
        val cy = oy + s * 0.41f
        val r = s * 0.175f
        fun petal(dx: Float, dy: Float, spread: Float, color: Color, alpha: Float = 1f) {
            val px = -dy * spread
            val py = dx * spread
            val path =
                Path().apply {
                    moveTo(cx, cy)
                    cubicTo(
                        cx + dx * 0.35f + px,
                        cy + dy * 0.35f + py,
                        cx + dx * 0.85f + px * 0.6f,
                        cy + dy * 0.85f + py * 0.6f,
                        cx + dx,
                        cy + dy,
                    )
                    cubicTo(
                        cx + dx * 0.85f - px * 0.6f,
                        cy + dy * 0.85f - py * 0.6f,
                        cx + dx * 0.35f - px,
                        cy + dy * 0.35f - py,
                        cx,
                        cy,
                    )
                    close()
                }
            drawPath(path, color = color, alpha = alpha)
        }
        val d = r * 0.72f
        petal(-d, -d, 0.42f, petalBlush, 0.9f)
        petal(d, -d, 0.42f, petalBlush, 0.9f)
        petal(-d, d, 0.42f, petalBlush, 0.9f)
        petal(d, d, 0.42f, petalBlush, 0.9f)
        petal(-r * 1.05f, 0f, 0.38f, petalSoft, 0.9f)
        petal(r * 1.05f, 0f, 0.38f, petalSoft, 0.9f)
        petal(0f, -r, 0.40f, petalMain, 0.95f)
        petal(0f, r, 0.40f, petalMain, 0.78f)
        drawCircle(color = screen, radius = s * 0.042f, center = Offset(cx, cy))
        drawCircle(color = frame, radius = s * 0.020f, center = Offset(cx, cy))
    }
}
