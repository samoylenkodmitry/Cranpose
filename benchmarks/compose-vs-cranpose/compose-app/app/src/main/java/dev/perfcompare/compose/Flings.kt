package dev.perfcompare.compose

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.ScrollableState
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.staggeredgrid.LazyVerticalStaggeredGrid
import androidx.compose.foundation.lazy.staggeredgrid.StaggeredGridCells
import androidx.compose.foundation.lazy.staggeredgrid.rememberLazyStaggeredGridState
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.perfcompare.shared.*
import kotlin.math.exp
import kotlin.math.floor
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** The posts repeat, so no fling reaches the end inside a measurement window. */
private const val ITEMS = 1_000_000
private val Spacing = 8.dp

/** Seconds between the starts of two flings, and between two turned pages. */
private const val PERIOD = 1f

/** How fast a fling loses its speed: the share left after this many seconds is 1/e. */
private const val DECAY = 0.325f

/** The height of a cell's picture, and the steps of a staggered one. */
private val Picture = 64.dp
private val PictureStep = 24.dp

/** What flings. */
enum class FlingKind {
    Grid,
    Staggered,
    Pager;

    companion object {
        fun fromName(name: String?): FlingKind = when (name) {
            "staggered" -> Staggered
            "pager" -> Pager
            else -> Grid
        }
    }
}

@Immutable
data class FlingLoad(
    val kind: FlingKind,
    /** The speed at which each fling starts, in dp a second. */
    val speed: Float,
    /** Cells side by side. */
    val columns: Int,
    /** Lines of cells on a page of the pager. */
    val rows: Int,
)

@Composable
fun ColumnScope.FlingsScreen(load: FlingLoad) {
    val posts = remember { posts() }
    when (load.kind) {
        FlingKind.Grid -> GridFlings(posts, load)
        FlingKind.Staggered -> StaggeredFlings(posts, load)
        FlingKind.Pager -> PagerFlings(posts, load)
    }
}

/** How far flings that start each [PERIOD] have gone [time] seconds after the first one, in dp. */
private fun flung(speed: Float, time: Float): Float {
    fun reach(seconds: Float) = speed * DECAY * (1f - exp(-seconds / DECAY))
    val whole = floor(time / PERIOD)
    return whole * reach(PERIOD) + reach(time - whole * PERIOD)
}

/** Moves a list by the flings, frame by frame. */
@Composable
private fun Flings(speed: Float, list: ScrollableState) {
    val density = LocalDensity.current.density
    LaunchedEffect(speed) {
        val start = withFrameNanos { it }
        var gone = 0f
        while (isActive) {
            val now = withFrameNanos { it }
            val reached = flung(speed, (now - start) / 1e9f)
            list.scrollBy((reached - gone) * density)
            gone = reached
        }
    }
}

@Composable
private fun ColumnScope.GridFlings(posts: List<Post>, load: FlingLoad) {
    val state = rememberLazyGridState()
    Flings(load.speed, state)
    LazyVerticalGrid(
        GridCells.Fixed(load.columns),
        Modifier
            .fillMaxWidth()
            .weight(1f),
        state = state,
        contentPadding = PaddingValues(Spacing),
        verticalArrangement = Arrangement.spacedBy(Spacing),
        horizontalArrangement = Arrangement.spacedBy(Spacing),
    ) {
        items(ITEMS, key = { it }, contentType = { 0 }) { index -> Cell(posts[index % posts.size], 0) }
    }
}

@Composable
private fun ColumnScope.StaggeredFlings(posts: List<Post>, load: FlingLoad) {
    val state = rememberLazyStaggeredGridState()
    Flings(load.speed, state)
    LazyVerticalStaggeredGrid(
        StaggeredGridCells.Fixed(load.columns),
        Modifier
            .fillMaxWidth()
            .weight(1f),
        state = state,
        contentPadding = PaddingValues(Spacing),
        verticalItemSpacing = Spacing,
        horizontalArrangement = Arrangement.spacedBy(Spacing),
    ) {
        items(ITEMS, key = { it }, contentType = { 0 }) { index ->
            Cell(posts[index % posts.size], index * 3 % 5)
        }
    }
}

@Composable
private fun ColumnScope.PagerFlings(posts: List<Post>, load: FlingLoad) {
    val state = rememberPagerState { ITEMS }
    LaunchedEffect(Unit) {
        val start = withFrameNanos { it }
        var page = 0
        while (isActive) {
            val now = withFrameNanos { it }
            val due = ((now - start) / 1e9f / PERIOD).toInt()
            if (due > page) {
                page = due
                launch { state.animateScrollToPage(due) }
            }
        }
    }
    HorizontalPager(
        state,
        Modifier
            .fillMaxWidth()
            .weight(1f),
    ) { page -> Page(posts, page, load) }
}

@Composable
private fun Page(posts: List<Post>, page: Int, load: FlingLoad) {
    Column(
        Modifier
            .fillMaxSize()
            .padding(Spacing),
        verticalArrangement = Arrangement.spacedBy(Spacing),
    ) {
        for (row in 0 until load.rows) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(Spacing)) {
                for (column in 0 until load.columns) {
                    val cell = (page * load.rows + row) * load.columns + column
                    Box(Modifier.weight(1f)) { Cell(posts[cell % posts.size], 0) }
                }
            }
        }
    }
}

/** A card: a picture, [steps] steps higher than the lowest, with a badge, a title and a name. */
@Composable
private fun Cell(post: Post, steps: Int) {
    Column(
        Modifier
            .fillMaxWidth()
            .background(Color.White, RoundedCornerShape(8.dp))
            .padding(6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(
            Modifier
                .fillMaxWidth()
                .height(Picture + PictureStep * steps)
                .background(CHIP_BACKGROUND[post.color], RoundedCornerShape(6.dp))
                .padding(6.dp),
        ) {
            Box(
                Modifier
                    .size(20.dp)
                    .background(PALETTE[post.color], RoundedCornerShape(10.dp)),
            )
        }
        BasicText(
            post.title,
            style = textStyle(12f, Color(0xFF111827), true),
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        BasicText(
            post.author,
            style = textStyle(10f, Color(0xFF4B5563), false),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}
