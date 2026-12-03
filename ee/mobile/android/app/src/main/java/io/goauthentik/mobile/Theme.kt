package io.goauthentik.mobile

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExperimentalMaterial3ExpressiveApi
import androidx.compose.material3.MaterialExpressiveTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.MotionScheme
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import java.net.URL
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** authentik brand orange. Too light for text on white; text and buttons use the primary colour. */
val Brand = Color(0xFFFD4B2D)

@OptIn(ExperimentalMaterial3ExpressiveApi::class)
@Composable
fun AuthentikTheme(content: @Composable () -> Unit) {
    val scheme = if (isSystemInDarkTheme()) {
        darkColorScheme(primary = Color(0xFFFF6A4D), onPrimary = Color.Black)
    } else {
        lightColorScheme(primary = Color(0xFFC4361B), onPrimary = Color.White)
    }
    MaterialExpressiveTheme(colorScheme = scheme, motionScheme = MotionScheme.expressive(), content = content)
}

/** Orange top bar with the white authentik logo. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BrandTopBar(
    title: String? = null,
    navigationIcon: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {}
) {
    TopAppBar(
        // The authentik wordmark on the main tab, the tab's title elsewhere.
        title = {
            if (title != null) {
                Text(title, color = Color.White, fontWeight = FontWeight.Bold)
            } else {
                Image(painterResource(R.drawable.logo_white), contentDescription = "authentik", Modifier.height(26.dp))
            }
        },
        navigationIcon = navigationIcon,
        actions = actions,
        colors = TopAppBarDefaults.topAppBarColors(
            containerColor = Brand,
            navigationIconContentColor = Color.White,
            actionIconContentColor = Color.White
        )
    )
}

// ponytail: in-memory only, refetched per launch; add a disk cache if icons get large or numerous.
private val icons = ConcurrentHashMap<String, ImageBitmap>()

/** The organisation's icon from its authentik brand, or the authentik mark when it has none or it can't be decoded. */
@Composable
fun OrgIcon(account: Account?, size: Dp = 40.dp) {
    val url = account?.brandIcon
    val bitmap by produceState(url?.let { icons[it] }, url) {
        if (url == null || value != null) return@produceState
        value = withContext(Dispatchers.IO) {
            // SVG favicons don't decode; they fall back to the authentik mark.
            runCatching { URL(url).openStream().use { BitmapFactory.decodeStream(it) }?.asImageBitmap() }.getOrNull()
        }?.also { icons[url] = it }
    }
    val shape = RoundedCornerShape(size * 0.25f)
    Box(
        Modifier.size(size).clip(shape).background(if (bitmap != null) Color.White else Brand),
        contentAlignment = Alignment.Center
    ) {
        val image = bitmap
        if (image != null) {
            Image(image, contentDescription = null, Modifier.padding(size * 0.12f))
        } else {
            Image(painterResource(R.drawable.icon_white), contentDescription = null, Modifier.padding(size * 0.15f))
        }
    }
}
