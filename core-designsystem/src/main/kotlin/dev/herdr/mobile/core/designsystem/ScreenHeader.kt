package dev.herdr.mobile.core.designsystem

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

/**
 * The one page title used by Home and Settings, so both screens start their
 * text on the same line and at the same size. (They used to differ by 20dp
 * horizontally, which was visible on every tab switch.)
 */
@Composable
fun ScreenHeader(
    title: String,
    modifier: Modifier = Modifier,
    titleTrailing: (@Composable () -> Unit)? = null,
    onTitleClick: (() -> Unit)? = null,
    subtitle: (@Composable () -> Unit)? = null,
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .padding(
                start = HerdrPageGutter + HerdrTextInset,
                end = HerdrPageGutter + HerdrTextInset,
                top = 20.dp,
                bottom = 12.dp,
            ),
    ) {
        androidx.compose.foundation.layout.Row(
            verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
            modifier = if (onTitleClick != null) {
                Modifier
                    .clip(MaterialTheme.shapes.medium)
                    .clickable(onClick = onTitleClick)
            } else {
                Modifier
            },
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.headlineLarge,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.semantics { heading() },
            )
            titleTrailing?.invoke()
        }
        subtitle?.invoke()
    }
}
