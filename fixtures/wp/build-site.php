<?php
/**
 * Builds the content-slice fixture site inside WordPress Playground, then
 * exports it. Run by generate.sh through blueprint.json; writes to /out
 * (mounted from fixtures/wp/.build).
 *
 * Deterministic: fixed dates, fixed upload folders, fresh install IDs.
 */
require '/wordpress/wp-load.php';
require_once ABSPATH . 'wp-admin/includes/image.php';
require_once ABSPATH . 'wp-admin/includes/file.php';
require_once ABSPATH . 'wp-admin/includes/media.php';
require_once ABSPATH . 'wp-admin/includes/export.php';
require_once ABSPATH . 'wp-includes/class-phpass.php';

$out = '/out';

// Act as the administrator, who has unfiltered_html: content is stored as an
// admin would save it (kses would otherwise strip the <script> test case).
wp_set_current_user( 1 );

update_option( 'blogname', 'Fixture Site' );
update_option( 'blogdescription', 'A WordPress site for import tests' );
update_option( 'permalink_structure', '/%year%/%monthnum%/%postname%/' );
update_option( 'timezone_string', 'UTC' );
flush_rewrite_rules();

// Authors.
$admin_id = 1;
wp_update_user( array( 'ID' => $admin_id, 'display_name' => 'Ada Admin', 'user_email' => 'ada@example.test' ) );
$editor_id = wp_insert_user( array(
	'user_login'   => 'eddie',
	'user_pass'    => 'correct horse battery staple',
	'user_email'   => 'eddie@example.test',
	'display_name' => 'Eddie Editor',
	'first_name'   => 'Eddie',
	'last_name'    => 'Editor',
	'role'         => 'editor',
) );

// Terms.
$cat_news   = wp_insert_term( 'News', 'category', array( 'slug' => 'news' ) )['term_id'];
$cat_guides = wp_insert_term( 'Guides', 'category', array( 'slug' => 'guides', 'description' => 'How-to articles' ) )['term_id'];
$cat_rust   = wp_insert_term( 'Rust Guides', 'category', array( 'slug' => 'rust-guides', 'parent' => $cat_guides ) )['term_id'];
foreach ( array( 'rust', 'wordpress', 'performance', 'migration' ) as $t ) {
	wp_insert_term( ucfirst( $t ), 'post_tag', array( 'slug' => $t ) );
}

// Images: small JPEGs generated with GD, sideloaded into fixed folders.
function fixture_image( $name, $w, $h, $rgb, $folder, $parent = 0, $alt = '' ) {
	$tmp = wp_tempnam( $name );
	$im  = imagecreatetruecolor( $w, $h );
	for ( $y = 0; $y < $h; $y += 20 ) {
		$c = imagecolorallocate( $im, $rgb[0], min( 255, $rgb[1] + intdiv( $y, 8 ) ), $rgb[2] );
		imagefilledrectangle( $im, 0, $y, $w, $y + 19, $c );
	}
	imagejpeg( $im, $tmp, 50 );
	imagedestroy( $im );
	$file = array( 'name' => $name, 'tmp_name' => $tmp, 'type' => 'image/jpeg', 'size' => filesize( $tmp ), 'error' => 0 );
	$up   = wp_handle_sideload( $file, array( 'test_form' => false ), $folder );
	if ( isset( $up['error'] ) ) {
		throw new Exception( $up['error'] );
	}
	$id = wp_insert_attachment( array(
		'post_mime_type' => 'image/jpeg',
		'post_title'     => pathinfo( $name, PATHINFO_FILENAME ),
		'post_excerpt'   => 'Caption for ' . $name,
		'post_content'   => '',
		'post_status'    => 'inherit',
		'post_date'      => str_replace( '/', '-', $folder ) . '-05 09:00:00',
	), $up['file'], $parent );
	wp_update_attachment_metadata( $id, wp_generate_attachment_metadata( $id, $up['file'] ) );
	if ( $alt ) {
		update_post_meta( $id, '_wp_attachment_image_alt', $alt );
	}
	return $id;
}

// One image above big_image_size_threshold (2560) so WordPress creates "-scaled".
$img_harbour = fixture_image( 'harbour.jpg', 2600, 400, array( 20, 60, 120 ), '2024/03', 0, 'A harbour at dawn' );
$img_ferris  = fixture_image( 'ferris.jpg', 640, 480, array( 200, 80, 40 ), '2024/03', 0, 'Ferris the crab' );
$img_office  = fixture_image( 'office.jpg', 800, 600, array( 60, 140, 60 ), '2024/05', 0, '' );
$img_chart   = fixture_image( 'chart.jpg', 480, 320, array( 120, 40, 160 ), '2024/05', 0, 'Bar chart of response times' );

function url_of( $id ) { return wp_get_attachment_url( $id ); }
function sized( $id, $size ) { return wp_get_attachment_image_src( $id, $size )[0]; }

// Pages (nested).
function fixture_post( $args ) {
	$defaults = array( 'post_status' => 'publish', 'post_author' => 1, 'comment_status' => 'closed' );
	$args     = array_merge( $defaults, $args );
	$args['post_date_gmt'] = $args['post_date'];
	$id = wp_insert_post( wp_slash( $args ), true );
	if ( is_wp_error( $id ) ) {
		throw new Exception( $id->get_error_message() );
	}
	return $id;
}

$about = fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'About Us',
	'post_name'    => 'about',
	'post_date'    => '2024-01-10 10:00:00',
	'menu_order'   => 1,
	'post_content' => "<!-- wp:paragraph -->\n<p>We build <strong>fast</strong> websites. Read our <a href=\"" . home_url( '/2024/02/hello-rust/' ) . "\">first post</a>.</p>\n<!-- /wp:paragraph -->\n\n"
		. "<!-- wp:image {\"id\":$img_harbour,\"sizeSlug\":\"large\",\"linkDestination\":\"none\"} -->\n<figure class=\"wp-block-image size-large\"><img src=\"" . sized( $img_harbour, 'large' ) . "\" alt=\"A harbour at dawn\" class=\"wp-image-$img_harbour\"/><figcaption class=\"wp-element-caption\">Our harbour office</figcaption></figure>\n<!-- /wp:image -->\n\n"
		. "<!-- wp:heading -->\n<h2 class=\"wp-block-heading\">Our values</h2>\n<!-- /wp:heading -->\n\n"
		. "<!-- wp:list -->\n<ul class=\"wp-block-list\"><!-- wp:list-item -->\n<li>Speed</li>\n<!-- /wp:list-item -->\n\n<!-- wp:list-item -->\n<li>Honesty</li>\n<!-- /wp:list-item --></ul>\n<!-- /wp:list -->",
) );
update_post_meta( $about, '_yoast_wpseo_title', 'About Us | Fixture Site' );
update_post_meta( $about, '_yoast_wpseo_metadesc', 'Who we are and what we value.' );
update_post_meta( $about, '_thumbnail_id', $img_harbour );

$team = fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Team',
	'post_name'    => 'team',
	'post_parent'  => $about,
	'post_date'    => '2024-01-11 10:00:00',
	'menu_order'   => 0,
	'post_content' => "<!-- wp:columns -->\n<div class=\"wp-block-columns\"><!-- wp:column -->\n<div class=\"wp-block-column\"><!-- wp:paragraph -->\n<p>Ada leads engineering.</p>\n<!-- /wp:paragraph --></div>\n<!-- /wp:column -->\n\n<!-- wp:column -->\n<div class=\"wp-block-column\"><!-- wp:paragraph -->\n<p>Eddie edits everything.</p>\n<!-- /wp:paragraph --></div>\n<!-- /wp:column --></div>\n<!-- /wp:columns -->",
) );

$history = fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'History',
	'post_name'    => 'history',
	'post_parent'  => $team,
	'post_date'    => '2024-01-12 10:00:00',
	'post_content' => "Founded in 2019 in a small harbour office.\n\nWe moved to Rust in 2024.",
) );

$contact = fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Contact',
	'post_name'    => 'contact',
	'post_date'    => '2024-01-13 10:00:00',
	'menu_order'   => 3,
	'post_content' => "Send us a message:\n\n[contact-form-7 id=\"42\" title=\"Contact form 1\"]\n\nOr email <a href=\"mailto:hello@example.test\">hello@example.test</a>.",
) );
update_post_meta( $contact, '_wp_page_template', 'page-contact.php' );

fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Services',
	'post_name'    => 'services',
	'post_date'    => '2024-01-14 10:00:00',
	'menu_order'   => 2,
	'post_content' => "<!-- wp:group {\"layout\":{\"type\":\"constrained\"}} -->\n<div class=\"wp-block-group\"><!-- wp:heading {\"level\":3} -->\n<h3 class=\"wp-block-heading\">Migration</h3>\n<!-- /wp:heading -->\n\n<!-- wp:paragraph -->\n<p>We move WordPress sites.</p>\n<!-- /wp:paragraph -->\n\n<!-- wp:buttons -->\n<div class=\"wp-block-buttons\"><!-- wp:button -->\n<div class=\"wp-block-button\"><a class=\"wp-block-button__link wp-element-button\" href=\"" . home_url( '/contact/' ) . "\">Get in touch</a></div>\n<!-- /wp:button --></div>\n<!-- /wp:buttons --></div>\n<!-- /wp:group -->\n\n"
		. "<!-- wp:acme/pricing-table {\"plans\":3,\"currency\":\"AUD\"} -->\n<div class=\"wp-block-acme-pricing-table\"><table><tr><th>Basic</th><td>\$10</td></tr></table></div>\n<!-- /wp:acme/pricing-table -->\n\n"
		. "<!-- wp:acme/newsletter-signup /-->",
) );

fixture_post( array(
	'post_type'    => 'page',
	'post_title'   => 'Internal Notes',
	'post_name'    => 'internal-notes',
	'post_status'  => 'private',
	'post_date'    => '2024-01-15 10:00:00',
	'post_content' => '<!-- wp:paragraph --><p>Private page content.</p><!-- /wp:paragraph -->',
) );

// Posts.
$posts = array(
	array( 'hello-rust', 'Hello Rust', '2024-02-01 08:00:00', array( $cat_news ), array( 'rust' ),
		"<!-- wp:paragraph -->\n<p>This is our <em>first</em> post about Rust.</p>\n<!-- /wp:paragraph -->\n\n"
		. "<!-- wp:code -->\n<pre class=\"wp-block-code\"><code>fn main() {\n    println!(\"hello &amp; welcome\");\n}</code></pre>\n<!-- /wp:code -->\n\n"
		. "<!-- wp:quote -->\n<blockquote class=\"wp-block-quote\"><!-- wp:paragraph -->\n<p>Fearless concurrency.</p>\n<!-- /wp:paragraph --><cite>The Rust Book</cite></blockquote>\n<!-- /wp:quote -->\n\n"
		. "<!-- wp:image {\"id\":$img_ferris,\"sizeSlug\":\"medium\"} -->\n<figure class=\"wp-block-image size-medium\"><img src=\"" . sized( $img_ferris, 'medium' ) . "\" alt=\"Ferris the crab\" class=\"wp-image-$img_ferris\"/></figure>\n<!-- /wp:image -->",
		$img_ferris ),
	array( 'classic-editor-post', 'A Classic Editor Post', '2024-02-10 08:00:00', array( $cat_guides ), array( 'wordpress' ),
		"This post was written in the classic editor.\nIt has a line break and <strong>bold text</strong>.\n\n"
		. '[caption id="attachment_' . $img_office . '" align="aligncenter" width="300"]<img class="size-medium wp-image-' . $img_office . '" src="' . sized( $img_office, 'medium' ) . '" alt="" width="300" height="225" /> The office in May[/caption]'
		. "\n\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n\n"
		. '[gallery ids="' . $img_ferris . ',' . $img_chart . '" columns="2"]'
		. "\n\n<ul>\n<li>One</li>\n<li>Two</li>\n</ul>\n\n[unknown_widget color=\"red\"]Inner text[/unknown_widget]",
		0 ),
	array( 'benchmarks', 'Benchmarks We Ran', '2024-05-20 08:00:00', array( $cat_rust ), array( 'rust', 'performance' ),
		"<!-- wp:heading {\"level\":2} -->\n<h2 class=\"wp-block-heading\">Results</h2>\n<!-- /wp:heading -->\n\n"
		. "<!-- wp:image {\"id\":$img_chart} -->\n<figure class=\"wp-block-image\"><img src=\"" . url_of( $img_chart ) . "\" alt=\"Bar chart of response times\" class=\"wp-image-$img_chart\"/></figure>\n<!-- /wp:image -->\n\n"
		. "<!-- wp:list {\"ordered\":true,\"start\":3} -->\n<ol start=\"3\" class=\"wp-block-list\"><!-- wp:list-item -->\n<li>Third</li>\n<!-- /wp:list-item -->\n\n<!-- wp:list-item -->\n<li>Fourth<!-- wp:list -->\n<ul class=\"wp-block-list\"><!-- wp:list-item -->\n<li>Nested</li>\n<!-- /wp:list-item --></ul>\n<!-- /wp:list --></li>\n<!-- /wp:list-item --></ol>\n<!-- /wp:list -->\n\n"
		. "<!-- wp:separator -->\n<hr class=\"wp-block-separator has-alpha-channel-opacity\"/>\n<!-- /wp:separator -->\n\n"
		. "<!-- wp:preformatted -->\n<pre class=\"wp-block-preformatted\">p50  1.2 ms\np99  4.8 ms</pre>\n<!-- /wp:preformatted -->\n\n"
		. "<!-- wp:spacer {\"height\":\"40px\"} -->\n<div style=\"height:40px\" aria-hidden=\"true\" class=\"wp-block-spacer\"></div>\n<!-- /wp:spacer -->\n\n"
		. "<!-- wp:table -->\n<figure class=\"wp-block-table\"><table><tbody><tr><td>p50</td><td>1.2</td></tr></tbody></table></figure>\n<!-- /wp:table -->",
		$img_chart ),
	array( 'embed-and-html', 'Embeds and Custom HTML', '2024-06-01 08:00:00', array( $cat_news ), array( 'wordpress' ),
		"<!-- wp:embed {\"url\":\"https://www.youtube.com/watch?v=dQw4w9WgXcQ\",\"type\":\"video\",\"providerNameSlug\":\"youtube\"} -->\n<figure class=\"wp-block-embed is-type-video is-provider-youtube wp-block-embed-youtube\"><div class=\"wp-block-embed__wrapper\">\nhttps://www.youtube.com/watch?v=dQw4w9WgXcQ\n</div></figure>\n<!-- /wp:embed -->\n\n"
		. "<!-- wp:html -->\n<div class=\"callout\" onclick=\"alert(1)\"><script>alert('x')</script>Custom <b>HTML</b> block</div>\n<!-- /wp:html -->\n\n"
		. "<!-- wp:gallery {\"linkTo\":\"none\"} -->\n<figure class=\"wp-block-gallery has-nested-images columns-default is-cropped\"><!-- wp:image {\"id\":$img_ferris} -->\n<figure class=\"wp-block-image\"><img src=\"" . url_of( $img_ferris ) . "\" alt=\"Ferris the crab\" class=\"wp-image-$img_ferris\"/></figure>\n<!-- /wp:image -->\n\n<!-- wp:image {\"id\":$img_office} -->\n<figure class=\"wp-block-image\"><img src=\"" . url_of( $img_office ) . "\" alt=\"\" class=\"wp-image-$img_office\"/></figure>\n<!-- /wp:image --></figure>\n<!-- /wp:gallery -->\n\n"
		. "<!-- wp:shortcode -->\n[contact-form-7 id=\"42\"]\n<!-- /wp:shortcode -->",
		0 ),
	array( 'migration-checklist', 'Migration Checklist', '2024-06-15 08:00:00', array( $cat_guides ), array( 'migration', 'wordpress' ),
		"<!-- wp:paragraph -->\n<p>Check your <a href=\"" . home_url( '/about/' ) . "\">about page</a>, your <a href=\"" . home_url( '/?p=1' ) . "\">old links</a> and your <a href=\"https://example.org/\">external links</a>.</p>\n<!-- /wp:paragraph -->\n\n"
		. "<!-- wp:paragraph {\"align\":\"center\"} -->\n<p class=\"has-text-align-center\">Line one<br>Line two</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'unicode-post', 'Ünïcödé & “Quotes”', '2024-07-01 08:00:00', array( $cat_news ), array(),
		"<!-- wp:paragraph -->\n<p>Emoji 🦀, CJK 漢字, and RTL עברית.</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'yoast-post', 'Post With SEO Meta', '2024-07-10 08:00:00', array( $cat_news ), array( 'performance' ),
		"<!-- wp:paragraph -->\n<p>Search engines love this one.</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'rank-math-post', 'Post With Rank Math', '2024-07-11 08:00:00', array( $cat_news ), array(),
		"<!-- wp:paragraph -->\n<p>Rank Math was used here.</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'editor-post', 'Written by the Editor', '2024-08-01 08:00:00', array( $cat_guides ), array( 'wordpress' ),
		"Plain classic text without any tags.",
		0 ),
	array( 'draft-post', 'A Draft Post', '2024-08-15 08:00:00', array( $cat_news ), array(),
		"<!-- wp:paragraph -->\n<p>Not finished yet.</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'scheduled-post', 'A Scheduled Post', '2030-01-01 08:00:00', array( $cat_news ), array(),
		"<!-- wp:paragraph -->\n<p>From the future.</p>\n<!-- /wp:paragraph -->",
		0 ),
	array( 'trashed-post', 'A Trashed Post', '2024-03-03 08:00:00', array( $cat_news ), array(),
		"<!-- wp:paragraph -->\n<p>Deleted.</p>\n<!-- /wp:paragraph -->",
		0 ),
);
$ids = array();
foreach ( $posts as $p ) {
	list( $slug, $title, $date, $cats, $tags, $content, $thumb ) = $p;
	$status = 'publish';
	if ( 'draft-post' === $slug ) { $status = 'draft'; }
	if ( 'scheduled-post' === $slug ) { $status = 'future'; }
	$author = 'editor-post' === $slug ? $editor_id : 1;
	$id = fixture_post( array(
		'post_type'     => 'post',
		'post_title'    => $title,
		'post_name'     => $slug,
		'post_date'     => $date,
		'post_status'   => $status,
		'post_author'   => $author,
		'post_content'  => $content,
		'post_excerpt'  => 'hello-rust' === $slug ? 'A short hand-written excerpt.' : '',
		'post_category' => $cats,
		'tags_input'    => $tags,
		'comment_status'=> 'open',
	) );
	if ( $thumb ) {
		update_post_meta( $id, '_thumbnail_id', $thumb );
	}
	$ids[ $slug ] = $id;
}
// Draft posts have no saved post_date_gmt in real WordPress: zero it so the importer's fallback is exercised.
global $wpdb;
$wpdb->update( $wpdb->posts, array( 'post_date_gmt' => '0000-00-00 00:00:00' ), array( 'ID' => $ids['draft-post'] ) );
wp_trash_post( $ids['trashed-post'] );
update_post_meta( $ids['yoast-post'], '_yoast_wpseo_title', 'SEO Title From Yoast' );
update_post_meta( $ids['yoast-post'], '_yoast_wpseo_metadesc', 'Meta description from Yoast.' );
update_post_meta( $ids['rank-math-post'], 'rank_math_title', 'SEO Title From Rank Math' );
update_post_meta( $ids['rank-math-post'], 'rank_math_description', 'Meta description from Rank Math.' );
update_post_meta( $ids['hello-rust'], 'custom_rating', 5 );
update_post_meta( $ids['hello-rust'], 'custom_list', array( 'a' => 1, 'b' => array( 'x', 'y' ) ) );

wp_insert_comment( array(
	'comment_post_ID' => $ids['hello-rust'],
	'comment_author'  => 'Visitor',
	'comment_content' => 'Great post!',
	'comment_date'    => '2024-02-02 10:00:00',
	'comment_approved'=> 1,
) );

// A nav menu (exported as nav_menu_item posts; the slice importer skips them).
$menu = wp_create_nav_menu( 'Main' );
wp_update_nav_menu_item( $menu, 0, array( 'menu-item-object-id' => $about, 'menu-item-object' => 'page', 'menu-item-type' => 'post_type', 'menu-item-status' => 'publish' ) );

// Export (all content, like Tools → Export → All content).
ob_start();
export_wp( array( 'content' => 'all' ) );
$xml = ob_get_clean();
file_put_contents( "$out/basic-site.xml", $xml );

// Password hash vectors for the cms-wp verifiers.
$hasher = new PasswordHash( 8, true );
$vectors = array(
	'wordpress_version' => get_bloginfo( 'version' ),
	'php_version'       => PHP_VERSION,
	'password'          => 'correct horse battery staple',
	'wrong_password'    => 'Correct horse battery staple',
	'wp_hash_password'  => wp_hash_password( 'correct horse battery staple' ),
	'phpass_portable'   => $hasher->HashPassword( 'correct horse battery staple' ),
	'bcrypt_plain'      => password_hash( 'correct horse battery staple', PASSWORD_BCRYPT ),
	'stored_editor'     => $wpdb->get_var( $wpdb->prepare( "SELECT user_pass FROM {$wpdb->users} WHERE ID = %d", $editor_id ) ),
	'unicode_password'  => 'pässwörd 🦀',
	'unicode_wp_hash'   => wp_hash_password( 'pässwörd 🦀' ),
	'long_password'     => str_repeat( 'x', 100 ),
	'long_wp_hash'      => wp_hash_password( str_repeat( 'x', 100 ) ),
);
file_put_contents( "$out/password-vectors.json", json_encode( $vectors, JSON_PRETTY_PRINT | JSON_UNESCAPED_UNICODE | JSON_UNESCAPED_SLASHES ) );

// Uploads.
$uploads = wp_upload_dir()['basedir'];
$it = new RecursiveIteratorIterator( new RecursiveDirectoryIterator( $uploads, FilesystemIterator::SKIP_DOTS ) );
foreach ( $it as $f ) {
	$rel  = substr( $f->getPathname(), strlen( $uploads ) + 1 );
	$dest = "$out/uploads/$rel";
	if ( ! is_dir( dirname( $dest ) ) ) {
		mkdir( dirname( $dest ), 0777, true );
	}
	copy( $f->getPathname(), $dest );
}
echo "fixture done\n";
