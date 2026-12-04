<?php
/**
 * Builds the M5 fixture site (E14-01) through WordPress APIs, then exports it.
 * Run by generate.sh with `wp eval-file`; writes to /out (fixtures/wp-site/.build).
 *
 * 200 published posts and 50 published pages, plus the PLAN §3 edge cases:
 * serialized meta, mojibake, zero post_date_gmt, http/https/www URL variants,
 * -scaled images, missing sub-sizes, sticky_posts, shortcodes, oEmbed lines,
 * dynamic blocks with empty saved HTML, a missing-plugin block, and legacy and
 * current password hashes. assert-fixture.php checks every one of them.
 *
 * Deterministic content: fixed dates, a seeded generator, fresh install IDs.
 * Password hashes are salted, so they differ on every run.
 */
global $wpdb;

require_once ABSPATH . 'wp-admin/includes/image.php';
require_once ABSPATH . 'wp-admin/includes/file.php';
require_once ABSPATH . 'wp-admin/includes/media.php';
require_once ABSPATH . 'wp-admin/includes/export.php';
require_once ABSPATH . WPINC . '/class-phpass.php';

const FX_OUT       = '/out';
const FX_PUBLISHED = array( 'post' => 200, 'page' => 50 );
const FX_WORDS     = array(
	'rust', 'cargo', 'borrow', 'async', 'tokio', 'wasm', 'module', 'template', 'cache', 'query',
	'index', 'postgres', 'schema', 'release', 'deploy', 'sandbox', 'harbour', 'crab', 'migration',
	'content', 'editor', 'theme', 'plugin', 'block', 'render', 'latency', 'throughput', 'budget',
	'trace', 'metric', 'the', 'a', 'with', 'for', 'our', 'fast', 'small', 'careful', 'every', 'new',
);
mt_srand( 1401 );

// Act as the administrator, who has unfiltered_html: content is stored as an
// admin would save it (kses would otherwise strip the <script> test case).
wp_set_current_user( 1 );
// No mail server here: drop the user-change notifications instead of trying sendmail.
add_filter( 'pre_wp_mail', '__return_false' );

update_option( 'blogname', 'Fixture Site' );
update_option( 'blogdescription', 'A WordPress site for import tests' );
update_option( 'permalink_structure', '/%year%/%monthnum%/%postname%/' );
// Not UTC, so a zero post_date_gmt can't be recovered by copying post_date.
update_option( 'timezone_string', 'Australia/Sydney' );
update_option( 'posts_per_page', 10 );
flush_rewrite_rules();

// Start from an empty site so the counts are exact (and no install-time dates leak in).
foreach ( get_posts( array( 'post_type' => 'any', 'post_status' => 'any', 'numberposts' => -1 ) ) as $p ) {
	wp_delete_post( $p->ID, true );
}
foreach ( get_comments() as $c ) {
	wp_delete_comment( $c->comment_ID, true );
}

/* ------------------------------------------------------------------ users */

// Every format WordPress 7.1 accepts at login. $wp$2y$ is what 6.8+ writes;
// $P$ is phpass (pre-6.8 sites); $2y$ is plain bcrypt (bcrypt plugins); a bare
// MD5 is a pre-2.5 hash that WordPress still accepts and rehashes.
$users = array(
	array( 'admin', 'Ada Admin', 'administrator', 'admin fixture password', 'wp' ),
	array( 'eddie', 'Eddie Editor', 'editor', 'correct horse battery staple', 'wp' ),
	array( 'phil', 'Phil Author', 'author', 'Tr0ub4dor&3', 'phpass' ),
	array( 'bree', 'Bree Contributor', 'contributor', 'bcrypt plugin password', 'bcrypt' ),
	array( 'mona', 'Mona Subscriber', 'subscriber', 'letmein-legacy', 'md5' ),
	array( 'ulla', 'Ulla Ünicode', 'subscriber', 'pässwörd 🦀', 'wp' ),
);
$uid     = array();
$phpass  = new PasswordHash( 8, true );
$userout = array();
foreach ( $users as list( $login, $name, $role, $password, $format ) ) {
	list( $first, $last ) = explode( ' ', $name, 2 );
	$fields = array(
		'user_login'   => $login,
		'user_email'   => "$login@example.test",
		'display_name' => $name,
		'first_name'   => $first,
		'last_name'    => $last,
		'role'         => $role,
	);
	if ( 'admin' === $login ) {
		$id = wp_update_user( array_merge( $fields, array( 'ID' => 1 ) ) );
		wp_set_password( $password, 1 );
	} else {
		$id = wp_insert_user( array_merge( $fields, array( 'user_pass' => $password ) ) );
	}
	if ( is_wp_error( $id ) ) {
		throw new Exception( "$login: " . $id->get_error_message() );
	}
	$hash = array(
		'wp'     => null,
		'phpass' => $phpass->HashPassword( $password ),
		'bcrypt' => password_hash( $password, PASSWORD_BCRYPT ),
		'md5'    => md5( $password ),
	)[ $format ];
	if ( $hash ) {
		$wpdb->update( $wpdb->users, array( 'user_pass' => $hash ), array( 'ID' => $id ) );
	}
	$uid[ $login ] = $id;
	$userout[]     = array( 'login' => $login, 'email' => "$login@example.test", 'role' => $role, 'password' => $password, 'hash_format' => $format );
}
array_map( 'clean_user_cache', $uid );

/* ------------------------------------------------------------------ terms */

function fx_term( $name, $tax, $args = array() ) {
	$t = wp_insert_term( $name, $tax, $args );
	if ( is_wp_error( $t ) ) {
		throw new Exception( "$name: " . $t->get_error_message() );
	}
	return $t['term_id'];
}
$cat = array();
$cat['news']          = fx_term( 'News', 'category', array( 'slug' => 'news' ) );
$cat['guides']        = fx_term( 'Guides', 'category', array( 'slug' => 'guides', 'description' => 'How-to articles' ) );
$cat['rust-guides']   = fx_term( 'Rust Guides', 'category', array( 'slug' => 'rust-guides', 'parent' => $cat['guides'] ) );
$cat['advanced-rust'] = fx_term( 'Advanced Rust', 'category', array( 'slug' => 'advanced-rust', 'parent' => $cat['rust-guides'] ) );
$cat['events']        = fx_term( 'Events', 'category', array( 'slug' => 'events' ) );
$cat['cafe']          = fx_term( 'Café Culture', 'category' ); // slug from remove_accents: cafe-culture
$tag_names = array( 'rust', 'wordpress', 'performance', 'migration', 'wasm', 'postgres', 'caching', 'security', 'accessibility', 'release-notes', 'tutorial', 'opinion' );
foreach ( $tag_names as $t ) {
	fx_term( ucwords( str_replace( '-', ' ', $t ) ), 'post_tag', array( 'slug' => $t ) );
}
fx_term( '漢字', 'post_tag' ); // slug is stored percent-encoded: %e6%bc%a2%e5%ad%97
$tag_names[] = '漢字';

/* ------------------------------------------------------------------ media */

function fx_sideload( $name, $tmp, $mime, $folder, $alt = '' ) {
	$file = array( 'name' => $name, 'tmp_name' => $tmp, 'type' => $mime, 'size' => filesize( $tmp ), 'error' => 0 );
	$up   = wp_handle_sideload( $file, array( 'test_form' => false ), $folder );
	if ( isset( $up['error'] ) ) {
		throw new Exception( "$name: {$up['error']}" );
	}
	$id = wp_insert_attachment( array(
		'post_mime_type' => $mime,
		'post_title'     => pathinfo( $name, PATHINFO_FILENAME ),
		'post_excerpt'   => 'Caption for ' . $name,
		'post_content'   => '',
		'post_status'    => 'inherit',
		'post_date'      => str_replace( '/', '-', $folder ) . '-05 09:00:00',
	), $up['file'], 0, true );
	if ( is_wp_error( $id ) ) {
		throw new Exception( "$name: " . $id->get_error_message() );
	}
	wp_update_attachment_metadata( $id, wp_generate_attachment_metadata( $id, $up['file'] ) );
	if ( $alt ) {
		update_post_meta( $id, '_wp_attachment_image_alt', $alt );
	}
	return $id;
}

// Small striped images generated with GD.
function fx_image( $name, $w, $h, $rgb, $folder, $alt = '' ) {
	$tmp = wp_tempnam( $name );
	$im  = imagecreatetruecolor( $w, $h );
	for ( $y = 0; $y < $h; $y += 20 ) {
		$c = imagecolorallocate( $im, $rgb[0], min( 255, $rgb[1] + intdiv( $y, 8 ) ), $rgb[2] );
		imagefilledrectangle( $im, 0, $y, $w, $y + 19, $c );
	}
	$png = str_ends_with( $name, '.png' );
	$png ? imagepng( $im, $tmp ) : imagejpeg( $im, $tmp, 50 );
	return fx_sideload( $name, $tmp, $png ? 'image/png' : 'image/jpeg', $folder, $alt );
}

$img = array();
// Above big_image_size_threshold (2560): WordPress keeps the original and makes "-scaled".
$img['harbour']  = fx_image( 'harbour.jpg', 2600, 400, array( 20, 60, 120 ), '2019/03', 'A harbour at dawn' );
$img['skyline']  = fx_image( 'skyline.jpg', 3000, 1000, array( 90, 90, 140 ), '2021/07', 'City skyline at night' );
$img['ferris']   = fx_image( 'ferris.jpg', 640, 480, array( 200, 80, 40 ), '2019/06', 'Ferris the crab' );
$img['office']   = fx_image( 'office.jpg', 800, 600, array( 60, 140, 60 ), '2020/02' ); // no alt
$img['chart']    = fx_image( 'chart.jpg', 480, 320, array( 120, 40, 160 ), '2020/11', 'Bar chart of response times' );
$img['logo']     = fx_image( 'logo.png', 300, 300, array( 240, 120, 0 ), '2022/01', 'Fixture Site logo' );
$img['team']     = fx_image( 'team.jpg', 1200, 800, array( 30, 100, 100 ), '2022/05', 'The team on the wharf' );
$img['lost']     = fx_image( 'lost.jpg', 900, 600, array( 140, 20, 20 ), '2023/04', 'A photo whose file is gone' );
$img['banner']   = fx_image( 'banner.jpg', 1600, 400, array( 10, 30, 60 ), '2024/08', 'Conference banner' );
$pdf             = wp_tempnam( 'brochure.pdf' );
file_put_contents( $pdf, "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n" );
$img['brochure'] = fx_sideload( 'brochure.pdf', $pdf, 'application/pdf', '2023/09' );
$content_images  = array( 'harbour', 'skyline', 'ferris', 'office', 'chart', 'logo', 'banner' );

// Missing sub-sizes: the metadata still lists medium and medium_large, but the files are gone.
$uploads   = wp_upload_dir()['basedir'];
$team_meta = wp_get_attachment_metadata( $img['team'] );
$team_dir  = $uploads . '/' . dirname( $team_meta['file'] );
foreach ( array( 'medium', 'medium_large' ) as $size ) {
	unlink( $team_dir . '/' . $team_meta['sizes'][ $size ]['file'] );
}
// A missing original: the attachment row and metadata exist, no file does.
$lost_meta = wp_get_attachment_metadata( $img['lost'] );
unlink( $uploads . '/' . $lost_meta['file'] );
foreach ( $lost_meta['sizes'] as $s ) {
	unlink( $uploads . '/' . dirname( $lost_meta['file'] ) . '/' . $s['file'] );
}

/* ---------------------------------------------------------- content helpers */

function fx_words( $n ) {
	$w = array();
	for ( $i = 0; $i < $n; $i++ ) {
		$w[] = FX_WORDS[ mt_rand( 0, count( FX_WORDS ) - 1 ) ];
	}
	return implode( ' ', $w );
}
function fx_sentence() {
	return ucfirst( fx_words( mt_rand( 6, 14 ) ) ) . '.';
}
function fx_para( $n = 3 ) {
	$s = array();
	for ( $i = 0; $i < $n; $i++ ) {
		$s[] = fx_sentence();
	}
	return implode( ' ', $s );
}
function b_p( $html ) {
	return "<!-- wp:paragraph -->\n<p>$html</p>\n<!-- /wp:paragraph -->";
}
function b_h( $text, $level = 2 ) {
	$attrs = 2 === $level ? '' : ' {"level":' . $level . '}';
	return "<!-- wp:heading$attrs -->\n<h$level class=\"wp-block-heading\">$text</h$level>\n<!-- /wp:heading -->";
}
function b_list( $items ) {
	$li = array_map( fn( $i ) => "<!-- wp:list-item -->\n<li>$i</li>\n<!-- /wp:list-item -->", $items );
	return "<!-- wp:list -->\n<ul class=\"wp-block-list\">" . implode( "\n\n", $li ) . "</ul>\n<!-- /wp:list -->";
}
function b_quote( $text, $cite ) {
	return "<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\">" . b_p( $text ) . "<cite>$cite</cite></blockquote>\n<!-- /wp:quote -->";
}
function fx_src( $id, $size ) {
	return 'full' === $size ? wp_get_attachment_url( $id ) : wp_get_attachment_image_src( $id, $size )[0];
}
function b_img( $id, $size = 'large' ) {
	$alt   = esc_attr( (string) get_post_meta( $id, '_wp_attachment_image_alt', true ) );
	$attrs = 'full' === $size ? "{\"id\":$id}" : "{\"id\":$id,\"sizeSlug\":\"$size\"}";
	$class = 'full' === $size ? 'wp-block-image' : "wp-block-image size-$size";
	return "<!-- wp:image $attrs -->\n<figure class=\"$class\"><img src=\"" . fx_src( $id, $size ) . "\" alt=\"$alt\" class=\"wp-image-$id\"/></figure>\n<!-- /wp:image -->";
}
function blocks( ...$b ) {
	return implode( "\n\n", $b );
}
function fx_post( $args ) {
	$args = array_merge( array( 'post_status' => 'publish', 'post_author' => 1, 'comment_status' => 'closed' ), $args );
	$id   = wp_insert_post( wp_slash( $args ), true );
	if ( is_wp_error( $id ) ) {
		throw new Exception( $args['post_title'] . ': ' . $id->get_error_message() );
	}
	return $id;
}
function fx_mojibake( $s ) {
	// UTF-8 bytes read as Windows-1252 and saved again as UTF-8: "Café" → "CafÃ©".
	return mb_convert_encoding( $s, 'UTF-8', 'Windows-1252' );
}

/* ------------------------------------------------------------------ pages */

$reusable = fx_post( array(
	'post_type'    => 'wp_block',
	'post_title'   => 'Call to action',
	'post_date'    => '2020-01-01 09:00:00',
	'post_content' => blocks( b_p( 'Moving from WordPress? <a href="' . home_url( '/contact/' ) . '">Talk to us</a>.' ) ),
) );

$pg = array();
$pg['home'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Home',
	'post_name'    => 'home',
	'post_date'    => '2019-01-01 09:00:00',
	'post_content' => blocks( b_h( 'Fast websites, honestly migrated' ), b_p( fx_para() ), b_img( $img['banner'], 'large' ), "<!-- wp:block {\"ref\":$reusable} /-->" ),
) );
$pg['blog'] = fx_post( array(
	'post_type'  => 'page',
	'post_title' => 'Blog',
	'post_name'  => 'blog',
	'post_date'  => '2019-01-01 09:05:00',
) );
$pg['about'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'About Us',
	'post_name'    => 'about',
	'post_date'    => '2019-01-10 10:00:00',
	'menu_order'   => 1,
	'post_content' => blocks( b_p( 'We build <strong>fast</strong> websites.' ), b_img( $img['harbour'], 'large' ), b_h( 'Our values' ), b_list( array( 'Speed', 'Honesty' ) ) ),
) );
update_post_meta( $pg['about'], '_yoast_wpseo_title', 'About Us | Fixture Site' );
update_post_meta( $pg['about'], '_yoast_wpseo_metadesc', 'Who we are and what we value.' );
update_post_meta( $pg['about'], '_thumbnail_id', $img['harbour'] );
$pg['team'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Team',
	'post_name'    => 'team',
	'post_parent'  => $pg['about'],
	'post_date'    => '2019-01-11 10:00:00',
	'post_content' => "<!-- wp:columns -->\n<div class=\"wp-block-columns\"><!-- wp:column -->\n<div class=\"wp-block-column\">" . b_p( 'Ada leads engineering.' ) . "</div>\n<!-- /wp:column -->\n\n<!-- wp:column -->\n<div class=\"wp-block-column\">" . b_p( 'Eddie edits everything.' ) . "</div>\n<!-- /wp:column --></div>\n<!-- /wp:columns -->",
) );
$pg['history'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'History',
	'post_name'    => 'history',
	'post_parent'  => $pg['team'],
	'post_date'    => '2019-01-12 10:00:00',
	'post_content' => "Founded in 2019 in a small harbour office.\n\nWe moved to Rust in 2024.",
) );
$pg['careers'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Careers',
	'post_name'    => 'careers',
	'post_parent'  => $pg['about'],
	'post_date'    => '2019-01-13 10:00:00',
	'post_content' => blocks( b_p( 'We are hiring Rust engineers.' ), "<!-- wp:block {\"ref\":$reusable} /-->" ),
) );
$pg['contact'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Contact',
	'post_name'    => 'contact',
	'post_date'    => '2019-01-14 10:00:00',
	'menu_order'   => 3,
	'post_content' => "Send us a message:\n\n[contact-form-7 id=\"42\" title=\"Contact form 1\"]\n\nOr email <a href=\"mailto:hello@example.test\">hello@example.test</a>.",
) );
update_post_meta( $pg['contact'], '_wp_page_template', 'page-contact.php' );
$pg['services'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Services',
	'post_name'    => 'services',
	'post_date'    => '2019-01-15 10:00:00',
	'menu_order'   => 2,
	'post_content' => "<!-- wp:group {\"layout\":{\"type\":\"constrained\"}} -->\n<div class=\"wp-block-group\">" . b_h( 'Migration', 3 ) . "\n\n" . b_p( 'We move WordPress sites.' ) . "\n\n<!-- wp:buttons -->\n<div class=\"wp-block-buttons\"><!-- wp:button -->\n<div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"" . home_url( '/contact/' ) . "\">Get in touch</a></div>\n<!-- /wp:button --></div>\n<!-- /wp:buttons --></div>\n<!-- /wp:group -->\n\n"
		// Blocks from plugins this site no longer has: one with saved HTML, one void.
		. "<!-- wp:acme/pricing-table {\"plans\":3,\"currency\":\"AUD\"} -->\n<div class=\"wp-block-acme-pricing-table\"><table><tr><th>Basic</th><td>\$10</td></tr></table></div>\n<!-- /wp:acme/pricing-table -->\n\n"
		. '<!-- wp:acme/newsletter-signup /-->',
) );
// remove_accents() makes Latin slugs ASCII ("Café" → cafe); Cyrillic has no
// transliteration, so this slug is stored percent-encoded (%d0%9e-%d0%bd%d0%b0%d1%81).
$pg['ru'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'О нас',
	'post_date'    => '2019-01-16 10:00:00',
	'post_content' => blocks( b_p( 'Мы делаем быстрые сайты.' ) ),
) );
// Dynamic blocks save no HTML: their output only exists when WordPress renders them.
$pg['archive-hub'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Archive Hub',
	'post_name'    => 'archive-hub',
	'post_date'    => '2019-01-17 10:00:00',
	'post_content' => blocks(
		b_p( 'Everything we have written, by date, topic and tag.' ),
		'<!-- wp:latest-posts {"postsToShow":5,"displayPostDate":true} /-->',
		'<!-- wp:archives {"displayAsDropdown":false,"showPostCounts":true} /-->',
		'<!-- wp:categories {"showHierarchy":true} /-->',
		'<!-- wp:calendar /-->',
		'<!-- wp:tag-cloud /-->',
		'<!-- wp:rss {"feedURL":"https://example.org/feed/","itemsToShow":3} /-->',
		"<!-- wp:latest-comments -->\n<!-- /wp:latest-comments -->",
		'<!-- wp:acme/events-list {"count":5} /-->',
		"<!-- wp:block {\"ref\":$reusable} /-->"
	),
) );
$pg['media'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Media Library',
	'post_name'    => 'media-library',
	'post_date'    => '2019-01-18 10:00:00',
	'post_content' => blocks(
		b_p( 'Our photos, including two whose files have gone missing.' ),
		b_img( $img['skyline'], 'full' ),      // the -scaled file is the attachment URL
		b_img( $img['team'], 'medium' ),       // a sub-size whose file is missing
		b_img( $img['lost'], 'large' ),        // an original whose file is missing
		b_img( $img['logo'], 'full' ),
		"<!-- wp:gallery {\"linkTo\":\"none\"} -->\n<figure class=\"wp-block-gallery has-nested-images columns-default is-cropped\">" . b_img( $img['ferris'], 'full' ) . "\n\n" . b_img( $img['chart'], 'full' ) . "</figure>\n<!-- /wp:gallery -->",
		"<!-- wp:file {\"id\":{$img['brochure']},\"href\":\"" . wp_get_attachment_url( $img['brochure'] ) . "\"} -->\n<div class=\"wp-block-file\"><a href=\"" . wp_get_attachment_url( $img['brochure'] ) . '">Our brochure</a><a href="' . wp_get_attachment_url( $img['brochure'] ) . "\" class=\"wp-block-file__button wp-element-button\" download>Download</a></div>\n<!-- /wp:file -->"
	),
) );
$pg['locations'] = fx_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Locations',
	'post_name'    => 'locations',
	'post_date'    => '2019-01-19 10:00:00',
	'post_content' => blocks( b_p( 'Where to find us.' ) ),
) );
$cities = array( 'Sydney', 'Melbourne', 'Brisbane', 'Perth', 'Adelaide', 'Hobart', 'Darwin', 'Canberra', 'Geelong', 'Newcastle', 'Wollongong', 'Cairns', 'Townsville', 'Ballarat', 'Bendigo', 'Launceston', 'Mackay', 'Toowoomba', 'Albury', 'Bunbury', 'Orange', 'Dubbo', 'Mildura', 'Wagga Wagga', 'Tamworth', 'Bathurst', 'Gladstone', 'Rockhampton', 'Shepparton', 'Warrnambool', 'Lismore', 'Broome', 'Alice Springs', 'Kalgoorlie', 'Geraldton', 'Port Macquarie', 'Coffs Harbour', 'Byron Bay' );
foreach ( array_slice( $cities, 0, FX_PUBLISHED['page'] - count( $pg ) ) as $i => $city ) {
	$classic = 0 === $i % 2;
	$body    = $classic
		? "Our $city office.\n\n" . fx_para( 2 ) . "\nCall in any weekday.\n\n" . ( 0 === $i % 3 ? "[acme_map lat=\"-33.86\" lng=\"151.21\" zoom=\"12\"]\n\n" : '' ) . 'Questions? <a href="' . home_url( '/contact/' ) . '">Contact us</a>.'
		: blocks( b_h( "Visit us in $city" ), b_p( fx_para( 2 ) ), b_p( 'Questions? <a href="' . home_url( '/contact/' ) . '">Contact us</a>.' ) );
	fx_post( array(
		'post_type'    => 'page',
		'post_title'   => $city,
		'post_parent'  => $pg['locations'],
		'post_date'    => sprintf( '2019-02-%02d 10:00:00', 1 + $i % 28 ),
		'menu_order'   => $i,
		'post_content' => $body,
	) );
}

// Not published, so not counted.
fx_post( array( 'post_type' => 'page', 'post_title' => 'Draft Page', 'post_name' => 'draft-page', 'post_status' => 'draft', 'post_date' => '2024-10-01 10:00:00', 'post_content' => b_p( 'Coming soon.' ) ) );
fx_post( array( 'post_type' => 'page', 'post_title' => 'Internal Notes', 'post_name' => 'internal-notes', 'post_status' => 'private', 'post_date' => '2019-01-20 10:00:00', 'post_content' => b_p( 'Private page content.' ) ) );

update_option( 'show_on_front', 'page' );
update_option( 'page_on_front', $pg['home'] );
update_option( 'page_for_posts', $pg['blog'] );

/* ------------------------------------------------------------------ posts */

$ids = array();
$special = array(
	array( 'hello-rust', 'Hello Rust', '2019-02-01 08:00:00', 'news', array( 'rust' ),
		blocks(
			b_p( 'This is our <em>first</em> post about Rust.' ),
			"<!-- wp:code -->\n<pre class=\"wp-block-code\"><code>fn main() {\n    println!(\"hello &amp; welcome\");\n}</code></pre>\n<!-- /wp:code -->",
			b_quote( 'Fearless concurrency.', 'The Rust Book' ),
			b_img( $img['ferris'], 'medium' )
		) ),
	array( 'classic-editor-post', 'A Classic Editor Post', '2019-04-10 08:00:00', 'guides', array( 'wordpress' ),
		"This post was written in the classic editor.\nIt has a line break and <strong>bold text</strong>.\n\n"
		. '[caption id="attachment_' . $img['office'] . '" align="aligncenter" width="300"]<img class="size-medium wp-image-' . $img['office'] . '" src="' . fx_src( $img['office'], 'medium' ) . '" alt="" width="300" height="225" /> The office in February[/caption]'
		. "\n\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n\n"
		. '[gallery ids="' . $img['ferris'] . ',' . $img['chart'] . '" columns="2"]'
		. "\n\n<ul>\n<li>One</li>\n<li>Two</li>\n</ul>\n\n[unknown_widget color=\"red\"]Inner text[/unknown_widget]" ),
	array( 'shortcode-zoo', 'Every Shortcode We Used', '2019-08-20 08:00:00', 'guides', array( 'wordpress', 'migration' ),
		"Shortcodes we have used over the years.\n\n"
		. "[embed]https://vimeo.com/76979871[/embed]\n\n"
		. "[audio src=\"https://media.example.org/podcast-episode-1.mp3\"]\n\n"
		. "[video src=\"https://media.example.org/clip.mp4\" width=\"640\" height=\"360\"]\n\n"
		. '[gallery ids="' . $img['harbour'] . ',' . $img['ferris'] . ',' . $img['chart'] . "\" columns=\"3\" link=\"file\"]\n\n"
		. '[caption id="attachment_' . $img['ferris'] . '" align="alignright" width="300"]<a href="' . fx_src( $img['ferris'], 'full' ) . '"><img class="size-medium wp-image-' . $img['ferris'] . '" src="' . fx_src( $img['ferris'], 'medium' ) . '" alt="Ferris the crab" width="300" height="225" /></a> Ferris, linked[/caption]'
		. "\n\n[acme_button url=\"/contact/\" style='primary' /]\n\n"
		. "To show a shortcode literally, write [[gallery]].\n\n"
		. "[acme_tabs][acme_tab title=\"One\"]First tab[/acme_tab][acme_tab title=\"Two\"]Second tab[/acme_tab][/acme_tabs]\n\n"
		. '[unknown_widget color="blue"]Inner text[/unknown_widget]' ),
	array( 'oembed-lines', 'Videos We Like', '2020-03-15 08:00:00', 'news', array( 'opinion' ),
		// A URL alone on a line becomes an embed; one inside a sentence stays a link.
		"Some videos we like.\n\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n\nA short link:\n\nhttps://youtu.be/dQw4w9WgXcQ\n\nhttps://vimeo.com/76979871\n\nhttps://twitter.com/WordPress/status/1234567890123456789\n\n"
		. "This one sits inside a sentence, so it stays a link: https://www.youtube.com/watch?v=dQw4w9WgXcQ in text.\n\n   https://wordpress.tv/2019/01/01/example/   \n\nThe end." ),
	array( 'embed-and-html', 'Embeds and Custom HTML', '2020-06-01 08:00:00', 'news', array( 'wordpress' ),
		blocks(
			"<!-- wp:embed {\"url\":\"https://www.youtube.com/watch?v=dQw4w9WgXcQ\",\"type\":\"video\",\"providerNameSlug\":\"youtube\"} -->\n<figure class=\"wp-block-embed is-type-video is-provider-youtube wp-block-embed-youtube\"><div class=\"wp-block-embed__wrapper\">\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n</div></figure>\n<!-- /wp:embed -->",
			"<!-- wp:html -->\n<div class=\"callout\" onclick=\"alert(1)\"><script>alert('x')</script>Custom <b>HTML</b> block</div>\n<!-- /wp:html -->",
			"<!-- wp:shortcode -->\n[contact-form-7 id=\"42\"]\n<!-- /wp:shortcode -->"
		) ),
	array( 'dynamic-blocks', 'Latest Everything', '2020-09-09 08:00:00', 'news', array(),
		blocks(
			b_p( 'The newest posts and comments, rendered by WordPress on every request.' ),
			'<!-- wp:latest-posts {"postsToShow":3} /-->',
			"<!-- wp:archives -->\n<!-- /wp:archives -->",
			'<!-- wp:acme/events-list {"count":3,"category":"events"} /-->'
		) ),
	array( 'url-variants', 'Links Everywhere', '2021-02-14 08:00:00', 'guides', array( 'migration' ), '' ), // body below: it links to posts made first
	array( 'mojibake-post', fx_mojibake( 'Café “Smart Quotes” — naïve' ), '2021-05-05 08:00:00', 'cafe', array(),
		blocks( b_p( 'Correct: Café, “quotes”, déjà vu.' ), b_p( 'Double-encoded by an old latin1 migration: ' . fx_mojibake( 'Café “quoted” – déjà vu' ) ) ) ),
	array( 'unicode-post', 'Ünïcödé & “Quotes”', '2021-07-01 08:00:00', 'news', array( '漢字' ),
		blocks( b_p( 'Emoji 🦀, CJK 漢字, and RTL עברית.' ) ) ),
	array( 'serialized-meta', 'Post With Plugin Meta', '2021-09-01 08:00:00', 'guides', array(),
		blocks( b_p( 'Plugins stored all sorts of things against this post.' ) ) ),
	array( 'zero-gmt-published', 'Published Without a GMT Date', '2022-01-20 08:00:00', 'news', array(),
		blocks( b_p( 'An old import left this post with a zero post_date_gmt.' ) ) ),
	array( 'password-protected', 'Members Only', '2022-03-03 08:00:00', 'news', array(),
		blocks( b_p( 'Only people with the password can read this.' ) ) ),
	array( 'comments-post', 'Tell Us What You Think', '2022-06-06 08:00:00', 'news', array( 'opinion' ),
		blocks( b_p( 'Comments are open.' ) ) ),
	array( 'yoast-post', 'Post With SEO Meta', '2022-07-10 08:00:00', 'news', array( 'performance' ),
		blocks( b_p( 'Search engines love this one.' ) ) ),
	array( 'rank-math-post', 'Post With Rank Math', '2022-07-11 08:00:00', 'news', array(),
		blocks( b_p( 'Rank Math was used here.' ) ) ),
	array( 'long-read', 'A Long Read in Two Pages', '2023-02-02 08:00:00', 'advanced-rust', array( 'rust', 'tutorial' ),
		blocks( b_p( fx_para( 4 ) ), "<!-- wp:more -->\n<!--more-->\n<!-- /wp:more -->", b_h( 'Part one' ), b_p( fx_para( 6 ) ), "<!-- wp:nextpage -->\n<!--nextpage-->\n<!-- /wp:nextpage -->", b_h( 'Part two' ), b_p( fx_para( 6 ) ) ) ),
	array( 'skyline-photo', 'The Skyline, Full Size', '2023-08-08 08:00:00', 'news', array(),
		blocks( b_p( 'The original was too big, so WordPress scaled it.' ), b_img( $img['skyline'], 'full' ) ) ),
);
$author_for = array( 'classic-editor-post' => 'eddie', 'shortcode-zoo' => 'phil', 'mojibake-post' => 'eddie', 'long-read' => 'phil' );
foreach ( $special as list( $slug, $title, $date, $c, $tags, $content ) ) {
	$ids[ $slug ] = fx_post( array(
		'post_type'      => 'post',
		'post_title'     => $title,
		'post_name'      => $slug,
		'post_date'      => $date,
		'post_author'    => $uid[ $author_for[ $slug ] ?? 'admin' ],
		'post_content'   => $content,
		'post_excerpt'   => 'hello-rust' === $slug ? 'A short hand-written excerpt.' : '',
		'post_category'  => array( $cat[ $c ] ),
		'tags_input'     => $tags,
		'comment_status' => 'open',
		'post_password'  => 'password-protected' === $slug ? 'fixture' : '',
	) );
}
update_post_meta( $ids['hello-rust'], '_thumbnail_id', $img['ferris'] );

// Every form of internal link the URL rewrite has to find.
$hello_path = wp_parse_url( get_permalink( $ids['hello-rust'] ), PHP_URL_PATH );
$links      = array(
	'canonical https'    => get_permalink( $ids['hello-rust'] ),
	'http'               => 'http://fixture.example.test' . $hello_path,
	'https www'          => 'https://www.fixture.example.test/about/',
	'http www'           => 'http://www.fixture.example.test/contact/',
	'protocol-relative'  => '//fixture.example.test/services/',
	'root-relative'      => '/about/team/',
	'?p='                => home_url( '/?p=' . $ids['shortcode-zoo'] ),
	'?page_id='          => home_url( '/?page_id=' . $pg['careers'] ),
	'category'           => get_category_link( $cat['rust-guides'] ),
	'tag'                => get_tag_link( get_term_by( 'slug', 'rust', 'post_tag' )->term_id ),
	'date archive'       => home_url( '/2019/03/' ),
	'author'             => get_author_posts_url( $uid['eddie'] ),
	'attachment page'    => get_attachment_link( $img['chart'] ),
	'http upload'        => str_replace( 'https://', 'http://', wp_get_attachment_url( $img['ferris'] ) ),
	'feed'               => home_url( '/feed/' ),
	'fragment and query' => get_permalink( $ids['hello-rust'] ) . '?utm_source=fixture#comments',
	'search'             => home_url( '/?s=rust' ),
	'percent-encoded'    => get_permalink( $pg['ru'] ),
	'external'           => 'https://example.org/',
);
$li = array();
foreach ( $links as $label => $url ) {
	$li[] = '<a href="' . esc_attr( $url ) . "\">$label</a>";
}
wp_update_post( wp_slash( array( 'ID' => $ids['url-variants'], 'post_content' => blocks( b_p( 'Links in every shape an old site collects:' ), b_list( $li ) ) ) ) );

// Serialized meta in the shapes plugins leave behind.
$sm = $ids['serialized-meta'];
update_post_meta( $sm, 'custom_rating', 5 );
update_post_meta( $sm, '_fixture_serialized', array( 'title' => 'Ünïcode 🦀', 'n' => 3, 'float' => 1.5, 'flag' => true, 'none' => null, 'nested' => array( 'a', array( 'b' => 'c' ) ) ) );
$obj         = new stdClass();
$obj->colour = 'red';
$obj->size   = 2;
update_post_meta( $sm, '_fixture_stdclass', $obj );
update_post_meta( $sm, '_fixture_double_serialized', serialize( array( 'x' => 1 ) ) ); // maybe_serialize wraps it again
$wpdb->insert( $wpdb->postmeta, array( 'post_id' => $sm, 'meta_key' => '_fixture_foreign_object', 'meta_value' => 'O:11:"Acme_Widget":1:{s:5:"title";s:5:"Hello";}' ) );
// Lengths left wrong by a search-replace that ignored serialization (31 bytes, says 30).
$wpdb->insert( $wpdb->postmeta, array( 'post_id' => $sm, 'meta_key' => '_fixture_broken_length', 'meta_value' => 'a:1:{s:3:"url";s:30:"https://fixture.example.test/x/";}' ) );

update_post_meta( $ids['yoast-post'], '_yoast_wpseo_title', 'SEO Title From Yoast' );
update_post_meta( $ids['yoast-post'], '_yoast_wpseo_metadesc', 'Meta description from Yoast.' );
update_post_meta( $ids['rank-math-post'], 'rank_math_title', 'SEO Title From Rank Math' );
update_post_meta( $ids['rank-math-post'], 'rank_math_description', 'Meta description from Rank Math.' );
$wpdb->update( $wpdb->posts, array( 'post_date_gmt' => '0000-00-00 00:00:00' ), array( 'ID' => $ids['zero-gmt-published'] ) );

$cp = $ids['comments-post'];
$c1 = wp_insert_comment( array( 'comment_post_ID' => $cp, 'comment_author' => 'Visitor', 'comment_author_email' => 'visitor@example.test', 'comment_content' => 'Great post!', 'comment_date' => '2022-06-07 10:00:00', 'comment_approved' => 1 ) );
wp_insert_comment( array( 'comment_post_ID' => $cp, 'comment_parent' => $c1, 'user_id' => 1, 'comment_author' => 'Ada Admin', 'comment_author_email' => 'admin@example.test', 'comment_content' => 'Thanks!', 'comment_date' => '2022-06-07 11:00:00', 'comment_approved' => 1 ) );
wp_insert_comment( array( 'comment_post_ID' => $cp, 'comment_author' => 'Unsure', 'comment_author_email' => 'unsure@example.test', 'comment_content' => 'Waiting for moderation.', 'comment_date' => '2022-06-08 10:00:00', 'comment_approved' => 0 ) );
wp_insert_comment( array( 'comment_post_ID' => $cp, 'comment_author' => 'Spammer', 'comment_author_url' => 'https://spam.example.org/', 'comment_content' => 'Buy now', 'comment_date' => '2022-06-09 10:00:00', 'comment_approved' => 'spam' ) );
wp_insert_comment( array( 'comment_post_ID' => $cp, 'comment_type' => 'pingback', 'comment_author' => 'Another Blog', 'comment_author_url' => 'https://blog.example.org/post/', 'comment_content' => '[…] linked here […]', 'comment_date' => '2022-06-10 10:00:00', 'comment_approved' => 1 ) );

// The rest of the 200: generated, mixed block and classic content.
$generated = FX_PUBLISHED['post'] - count( $special );
$authors   = array( 'admin', 'eddie', 'phil' );
$cats      = array( 'news', 'guides', 'rust-guides', 'advanced-rust', 'events', 'cafe' );
$prev      = $ids['hello-rust'];
$day0      = new DateTimeImmutable( '2019-01-07 08:30:00' );
for ( $n = 1; $n <= $generated; $n++ ) {
	$title = sprintf( 'Field Notes %03d: %s', $n, ucwords( fx_words( 3 ) ) );
	$link  = '<a href="' . ( 0 === $n % 7 ? str_replace( 'https://', 'http://', get_permalink( $prev ) ) : get_permalink( $prev ) ) . '">the previous notes</a>';
	$image = $img[ $content_images[ $n % count( $content_images ) ] ];
	switch ( $n % 4 ) {
		case 0:
			$body = blocks( b_p( fx_para() ), b_h( ucfirst( fx_words( 3 ) ) ), b_list( array( ucfirst( fx_words( 4 ) ), ucfirst( fx_words( 4 ) ), ucfirst( fx_words( 4 ) ) ) ), b_p( "Read $link." ) );
			break;
		case 1:
			$body = fx_para() . "\n\n" . fx_para( 2 ) . "\nA second line in the same paragraph.\n\nRead $link."
				. ( 0 === $n % 3 ? "\n\n[caption id=\"attachment_$image\" align=\"alignnone\" width=\"300\"]<img class=\"size-medium wp-image-$image\" src=\"" . fx_src( $image, 'medium' ) . "\" alt=\"\" width=\"300\" /> A photo[/caption]" : '' );
			break;
		case 2:
			$body = blocks( b_p( fx_para() ), b_img( $image, 0 === $n % 3 ? 'medium' : 'large' ), b_quote( ucfirst( fx_words( 8 ) ) . '.', 'Someone wise' ), b_p( "Read $link." ) );
			break;
		default:
			$body = fx_para( 2 ) . "\n\n" . ( 3 === $n % 12 ? "https://www.youtube.com/watch?v=dQw4w9WgXcQ\n\n" : '' ) . "Read $link.";
	}
	$tags = array();
	for ( $t = mt_rand( 0, 3 ); $t > 0; $t-- ) {
		$tags[] = $tag_names[ mt_rand( 0, count( $tag_names ) - 1 ) ];
	}
	$id = fx_post( array(
		'post_type'      => 'post',
		'post_title'     => $title,
		'post_date'      => $day0->modify( '+' . ( 12 * $n ) . ' days' )->format( 'Y-m-d H:i:s' ),
		'post_author'    => $uid[ $authors[ $n % 3 ] ],
		'post_content'   => $body,
		'post_category'  => array( $cat[ $cats[ $n % count( $cats ) ] ] ),
		'tags_input'     => array_unique( $tags ),
		'comment_status' => 'open',
	) );
	if ( 0 === $n % 5 ) {
		update_post_meta( $id, '_thumbnail_id', $image );
	}
	$ids[ "generated-$n" ] = $id;
	$prev                  = $id;
}
update_option( 'sticky_posts', array( $ids['hello-rust'], $ids['generated-50'], $ids['generated-120'] ) );

// Not published, so not counted. Drafts and pending posts get a zero post_date_gmt from WordPress itself.
fx_post( array( 'post_type' => 'post', 'post_title' => 'A Draft Post', 'post_name' => 'draft-post', 'post_status' => 'draft', 'post_date' => '2024-08-15 08:00:00', 'post_category' => array( $cat['news'] ), 'post_content' => b_p( 'Not finished yet.' ) ) );
fx_post( array( 'post_type' => 'post', 'post_title' => 'Awaiting Review', 'post_name' => 'pending-post', 'post_status' => 'pending', 'post_author' => $uid['bree'], 'post_date' => '2024-08-20 08:00:00', 'post_content' => b_p( 'A contributor wrote this.' ) ) );
fx_post( array( 'post_type' => 'post', 'post_title' => 'A Scheduled Post', 'post_name' => 'scheduled-post', 'post_date' => '2030-01-01 08:00:00', 'post_content' => b_p( 'From the future.' ) ) );
fx_post( array( 'post_type' => 'post', 'post_title' => 'A Private Post', 'post_name' => 'private-post', 'post_status' => 'private', 'post_date' => '2024-09-01 08:00:00', 'post_content' => b_p( 'Only logged-in editors see this.' ) ) );
wp_trash_post( fx_post( array( 'post_type' => 'post', 'post_title' => 'A Trashed Post', 'post_name' => 'trashed-post', 'post_date' => '2019-03-03 08:00:00', 'post_content' => b_p( 'Deleted.' ) ) ) );

/* ------------------------------------------------------------------ menus */

function fx_menu_item( $menu, $args ) {
	$id = wp_update_nav_menu_item( $menu, 0, array_merge( array( 'menu-item-status' => 'publish' ), $args ) );
	if ( is_wp_error( $id ) ) {
		throw new Exception( $id->get_error_message() );
	}
	return $id;
}
function fx_menu_page( $menu, $page, $parent = 0 ) {
	return fx_menu_item( $menu, array( 'menu-item-object-id' => $page, 'menu-item-object' => 'page', 'menu-item-type' => 'post_type', 'menu-item-parent-id' => $parent ) );
}
$main = wp_create_nav_menu( 'Main' );
fx_menu_page( $main, $pg['home'] );
$about_item = fx_menu_page( $main, $pg['about'] );
fx_menu_page( $main, $pg['team'], $about_item );
fx_menu_page( $main, $pg['careers'], $about_item );
fx_menu_page( $main, $pg['services'] );
fx_menu_page( $main, $pg['blog'] );
fx_menu_item( $main, array( 'menu-item-object-id' => $cat['news'], 'menu-item-object' => 'category', 'menu-item-type' => 'taxonomy' ) );
fx_menu_page( $main, $pg['locations'] );
fx_menu_item( $main, array( 'menu-item-title' => 'GitHub', 'menu-item-url' => 'https://github.com/example', 'menu-item-type' => 'custom' ) );
$footer = wp_create_nav_menu( 'Footer' );
fx_menu_page( $footer, $pg['contact'] );
fx_menu_page( $footer, $pg['ru'] );
fx_menu_item( $footer, array( 'menu-item-title' => 'RSS', 'menu-item-url' => home_url( '/feed/' ), 'menu-item-type' => 'custom' ) );

/* ------------------------------------------------------------ check, export */

// Menu items and updated posts are stamped "now"; pin them so reruns only differ in hashes and cron.
$wpdb->query( "UPDATE {$wpdb->posts} SET post_date = '2019-01-01 09:00:00', post_date_gmt = '2018-12-31 22:00:00' WHERE post_type = 'nav_menu_item'" );
$wpdb->query( "UPDATE {$wpdb->posts} SET post_modified = post_date, post_modified_gmt = post_date_gmt WHERE post_date_gmt <> '0000-00-00 00:00:00'" );

foreach ( FX_PUBLISHED as $type => $want ) {
	$got = (int) wp_count_posts( $type )->publish;
	if ( $got !== $want ) {
		throw new Exception( "published $type: $got, want $want" );
	}
}

// Keep generated secrets and per-run noise out of the committed dump.
$wpdb->query( "DELETE FROM {$wpdb->options} WHERE option_name LIKE '\\_transient\\_%' OR option_name LIKE '\\_site\\_transient\\_%' OR option_name LIKE '%\\_salt' OR option_name LIKE '%\\_key' OR option_name = 'recovery_keys'" );
$wpdb->query( "DELETE FROM {$wpdb->usermeta} WHERE meta_key = 'session_tokens'" );

// Oracle for the Rust unserializer (E14-03): every serialized value WordPress
// stored, with what PHP itself makes of it. Objects other than stdClass come
// back as __PHP_Incomplete_Class: those must be refused.
function fx_incomplete( $v ) {
	if ( $v instanceof __PHP_Incomplete_Class ) {
		return true;
	}
	foreach ( is_array( $v ) || is_object( $v ) ? (array) $v : array() as $x ) {
		if ( fx_incomplete( $x ) ) {
			return true;
		}
	}
	return false;
}
$goldens = array();
foreach ( array(
	'options'     => "SELECT option_name, option_value FROM {$wpdb->options} ORDER BY option_name",
	'postmeta'    => "SELECT CONCAT(meta_key, '#', post_id), meta_value FROM {$wpdb->postmeta} ORDER BY meta_id",
	'usermeta'    => "SELECT CONCAT(meta_key, '#', user_id), meta_value FROM {$wpdb->usermeta} ORDER BY umeta_id",
	'termmeta'    => "SELECT CONCAT(meta_key, '#', term_id), meta_value FROM {$wpdb->termmeta} ORDER BY meta_id",
	'commentmeta' => "SELECT CONCAT(meta_key, '#', comment_id), meta_value FROM {$wpdb->commentmeta} ORDER BY meta_id",
) as $table => $q ) {
	foreach ( $wpdb->get_results( $q, ARRAY_N ) as list( $key, $raw ) ) {
		if ( ! is_serialized( $raw ) ) {
			continue;
		}
		$v = @unserialize( $raw, array( 'allowed_classes' => array( 'stdClass' ) ) );
		$g = array( 'source' => "$table:$key", 'serialized' => $raw );
		if ( false === $v && 'b:0;' !== $raw ) {
			$g['outcome'] = 'malformed';
		} elseif ( fx_incomplete( $v ) ) {
			$g['outcome'] = 'refused';
		} else {
			$g['outcome'] = 'ok';
			$g['json']    = $v;
		}
		$goldens[] = $g;
	}
}
file_put_contents( FX_OUT . '/serialized.json', json_encode( $goldens, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_PRESERVE_ZERO_FRACTION | JSON_INVALID_UTF8_SUBSTITUTE | JSON_THROW_ON_ERROR ) . "\n" );

// Oracle for the Rust wpautop port (E14-07): WordPress's own output for every
// classic-editor item in the export, and for edge cases classic content has.
$autop = array();
foreach ( get_posts( array( 'post_type' => 'any', 'post_status' => 'any', 'numberposts' => -1, 'orderby' => 'ID', 'order' => 'ASC' ) ) as $p ) {
	if ( '' !== trim( $p->post_content ) && ! has_blocks( $p->post_content ) ) {
		$autop[] = array( 'source' => "post:{$p->post_name}", 'input' => $p->post_content, 'output' => wpautop( $p->post_content ) );
	}
}
$edge = array(
	"one\ntwo\n\nthree",
	"<p>already wrapped</p>\n\nloose text",
	"<div>block</div>\ntext after a block",
	"text\n<ul>\n<li>a</li>\n<li>b\n\nstill b</li>\n</ul>",
	"<pre>keep\n\n  spacing</pre>\n\nafter",
	"<script>var a = 1;\n\nvar b;</script>\n\ntext",
	"<style>p { color: red; }\n\n</style>",
	"<svg viewBox=\"0 0 1 1\">\n<path d=\"M0 0\"/>\n</svg>\n\nafter svg",
	"<!-- a comment -->\n\npara\n<!-- another\nmultiline -->",
	"<blockquote>quote\n\nsecond</blockquote>",
	"<table>\n<tr><td>a\n\nb</td></tr>\n</table>",
	"<select><option>a</option>\n<option>b</option></select>",
	"<object><param name=\"x\" value=\"y\">\n<embed src=\"a.swf\"></object>",
	"line<br>\nnext<br />\n\nnew",
	"[caption id=\"attachment_1\" width=\"300\"]<img src=\"a.jpg\" /> A caption[/caption]",
	"[gallery ids=\"1,2,3\"]\n\ntext after a gallery",
	"[audio src=\"https://ex.test/a.mp3\"]",
	"text [video src=\"https://ex.test/v.mp4\"] inline",
	"https://www.youtube.com/watch?v=x\n\nhttps://vimeo.com/1",
	"   leading and trailing   \n\n   space   ",
	"a\r\nb\r\n\r\nc",
	"tabs\tand\tspaces\n\n\tindented",
	"<h2>Heading</h2>\ntext under it\n<h3>Next</h3>",
	"<figure><img src=\"x.jpg\" />\n<figcaption>c</figcaption></figure>",
	"<hr>\n\n<hr />",
	"<address>1 Street\nTown</address>",
	"<dl><dt>t</dt>\n<dd>d</dd></dl>",
	"<form><input name=\"a\">\n<textarea>x\n\ny</textarea></form>",
	"&nbsp;\n\n&amp; entities",
	"Ünïcode 🦀\n\n漢字",
	"<span>inline</span>\n<em>more inline</em>\n\n<strong>end</strong>",
	"<math><mi>x</mi>\n</math>",
	"<details><summary>s</summary>\n\nbody</details>",
	"<iframe src=\"https://ex.test\"></iframe>\n\nafter",
	"",
);
foreach ( $edge as $i => $in ) {
	$autop[] = array( 'source' => "edge:$i", 'input' => $in, 'output' => wpautop( $in ) );
	$autop[] = array( 'source' => "edge-nobr:$i", 'input' => $in, 'br' => false, 'output' => wpautop( $in, false ) );
}
file_put_contents( FX_OUT . '/wpautop.json', json_encode( $autop, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR ) . "\n" );

ob_start();
export_wp( array( 'content' => 'all' ) );
file_put_contents( FX_OUT . '/site.xml', ob_get_clean() );

file_put_contents( FX_OUT . '/users.json', json_encode( array(
	'wordpress_version' => get_bloginfo( 'version' ),
	'php_version'       => PHP_VERSION,
	'users'             => $userout,
), JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES ) . "\n" );

$it = new RecursiveIteratorIterator( new RecursiveDirectoryIterator( $uploads, FilesystemIterator::SKIP_DOTS ) );
foreach ( $it as $f ) {
	$dest = FX_OUT . '/uploads/' . substr( $f->getPathname(), strlen( $uploads ) + 1 );
	if ( ! is_dir( dirname( $dest ) ) ) {
		mkdir( dirname( $dest ), 0777, true );
	}
	copy( $f->getPathname(), $dest );
}
WP_CLI::success( 'fixture site built' );
