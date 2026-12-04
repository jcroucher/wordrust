<?php
/**
 * Checks that the M5 fixture site (E14-01) has every edge case its cards rely
 * on. Reads only the outputs (site.xml, site.sql, users.json, uploads/), with
 * stock PHP 8 and no WordPress, so it runs after generate.sh and in CI.
 *
 *   php fixtures/wp-site/assert-fixture.php [fixtures/wp-site]
 *
 * Prints one line per check (TAP); exits 1 if any fails.
 */
$dir = rtrim( $argv[1] ?? __DIR__, '/' );
const HOST = 'fixture.example.test';

$n      = 0;
$failed = 0;
function check( $ok, $label, $detail = '' ) {
	global $n, $failed;
	$n++;
	if ( ! $ok ) {
		$failed++;
	}
	echo ( $ok ? 'ok' : 'not ok' ) . " $n - $label" . ( ! $ok && '' !== $detail ? "  # $detail" : '' ) . "\n";
}

foreach ( array( 'site.xml', 'site.sql', 'users.json', 'serialized.json', 'wpautop.json', 'uploads' ) as $f ) {
	if ( ! file_exists( "$dir/$f" ) ) {
		fwrite( STDERR, "missing $dir/$f\n" );
		exit( 1 );
	}
}

/* ------------------------------------------------------------- read WXR */

$doc = new DOMDocument();
if ( ! $doc->load( "$dir/site.xml", LIBXML_NONET | LIBXML_PARSEHUGE ) ) {
	fwrite( STDERR, "site.xml is not well-formed XML\n" );
	exit( 1 );
}
$x = new DOMXPath( $doc );
$x->registerNamespace( 'wp', 'http://wordpress.org/export/1.2/' );
$x->registerNamespace( 'content', 'http://purl.org/rss/1.0/modules/content/' );
$v = fn( $q, $ctx = null ) => ( $r = $x->query( $q, $ctx ) )->length ? $r->item( 0 )->textContent : '';

$items = array();
foreach ( $x->query( '/rss/channel/item' ) as $it ) {
	$meta = array();
	foreach ( $x->query( 'wp:postmeta', $it ) as $m ) {
		$meta[ $v( 'wp:meta_key', $m ) ] = $v( 'wp:meta_value', $m );
	}
	$comments = array();
	foreach ( $x->query( 'wp:comment', $it ) as $c ) {
		$comments[] = array( 'approved' => $v( 'wp:comment_approved', $c ), 'parent' => (int) $v( 'wp:comment_parent', $c ), 'type' => $v( 'wp:comment_type', $c ) );
	}
	$items[] = array(
		'id'       => (int) $v( 'wp:post_id', $it ),
		'type'     => $v( 'wp:post_type', $it ),
		'status'   => $v( 'wp:status', $it ),
		'slug'     => $v( 'wp:post_name', $it ),
		'title'    => $v( 'title', $it ),
		'content'  => $v( 'content:encoded', $it ),
		'gmt'      => $v( 'wp:post_date_gmt', $it ),
		'sticky'   => $v( 'wp:is_sticky', $it ),
		'password' => $v( 'wp:post_password', $it ),
		'url'      => $v( 'wp:attachment_url', $it ),
		'meta'     => $meta,
		'comments' => $comments,
	);
}
$by_slug  = array_column( $items, null, 'slug' );
$of_type  = fn( $type, $status = null ) => array_filter( $items, fn( $i ) => $i['type'] === $type && ( null === $status || $i['status'] === $status ) );
$all_html = implode( "\n", array_column( $items, 'content' ) );
$classic  = implode( "\n", array_map( fn( $i ) => $i['content'], array_filter( $items, fn( $i ) => 'post' === $i['type'] && ! str_contains( $i['content'], '<!-- wp:' ) ) ) );
$att      = array_column( $of_type( 'attachment' ), null, 'slug' ); // attachment slugs can repeat page slugs
$item     = fn( $slug ) => $by_slug[ $slug ] ?? array( 'content' => '', 'meta' => array(), 'comments' => array(), 'gmt' => '', 'status' => '', 'password' => '', 'url' => '', 'title' => '', 'id' => 0 );
$upload   = function ( $url ) use ( $dir ) {
	$p = wp_path( $url );
	return null === $p ? null : "$dir/uploads/$p";
};
function wp_path( $url ) {
	return preg_match( '~^https?://' . preg_quote( HOST, '~' ) . '/wp-content/uploads/(.+)$~', $url, $m ) ? $m[1] : null;
}

/* ----------------------------------------------------------- read dump */

$sql   = file_get_contents( "$dir/site.sql" );
$users = json_decode( file_get_contents( "$dir/users.json" ), true );

/* ------------------------------------------------------------ the checks */

check( '1.2' === $v( '/rss/channel/wp:wxr_version' ), 'WXR version 1.2' );
check( 'https://' . HOST === $v( '/rss/channel/wp:base_site_url' ), 'base site URL is https://' . HOST );
check( 200 === count( $of_type( 'post', 'publish' ) ), '200 published posts', count( $of_type( 'post', 'publish' ) ) . ' found' );
check( 50 === count( $of_type( 'page', 'publish' ) ), '50 published pages', count( $of_type( 'page', 'publish' ) ) . ' found' );
foreach ( array( 'draft', 'pending', 'future', 'private', 'trash' ) as $s ) {
	check( count( $of_type( 'post', $s ) ) > 0, "a $s post (not counted)" );
}
check( count( $of_type( 'page', 'draft' ) ) > 0 && count( $of_type( 'page', 'private' ) ) > 0, 'a draft page and a private page' );
check( $x->query( '/rss/channel/wp:author' )->length === 4, 'four authors (users who wrote something)' );
check( 1 === count( $of_type( 'wp_block' ) ) && str_contains( $all_html, '<!-- wp:block {"ref":' ), 'a reusable block and references to it' );

// Hierarchy and slugs.
$parent_of = array();
foreach ( $x->query( '/rss/channel/wp:category' ) as $c ) {
	$parent_of[ $v( 'wp:category_nicename', $c ) ] = $v( 'wp:category_parent', $c );
}
check( ( $parent_of['advanced-rust'] ?? '' ) === 'rust-guides' && ( $parent_of['rust-guides'] ?? '' ) === 'guides', 'categories nest three deep' );
check( isset( $parent_of['cafe-culture'] ), 'accented category name, ASCII slug' );
check( $x->query( "/rss/channel/wp:tag[wp:tag_slug='%e6%bc%a2%e5%ad%97']" )->length === 1, 'percent-encoded tag slug' );
check( count( array_filter( $of_type( 'page', 'publish' ), fn( $p ) => str_starts_with( $p['slug'], '%d0%' ) ) ) === 1, 'percent-encoded page slug' );
$depth = 0;
$ids   = array_column( $items, null, 'id' );
foreach ( $of_type( 'page', 'publish' ) as $p ) {
	$d = 0;
	for ( $q = $p; ( $pp = (int) $v( "/rss/channel/item[wp:post_id='{$q['id']}']/wp:post_parent" ) ) && isset( $ids[ $pp ] ); $q = $ids[ $pp ] ) {
		$d++;
	}
	$depth = max( $depth, $d );
}
check( $depth >= 2, 'pages nest three deep', "max depth $depth" );

// Serialized meta.
$sm = $item( 'serialized-meta' )['meta'];
$arr = @unserialize( $sm['_fixture_serialized'] ?? '', array( 'allowed_classes' => false ) );
check( is_array( $arr ) && 'Ünïcode 🦀' === $arr['title'], 'serialized array with multibyte strings (byte lengths)' );
check( str_starts_with( $sm['_fixture_stdclass'] ?? '', 'O:8:"stdClass"' ), 'serialized stdClass' );
check( str_starts_with( $sm['_fixture_foreign_object'] ?? '', 'O:11:"Acme_Widget"' ), 'serialized foreign object (must be refused)' );
check( preg_match( '/^s:\d+:"a:/', $sm['_fixture_double_serialized'] ?? '' ) === 1, 'double-serialized meta' );
check( false === @unserialize( $sm['_fixture_broken_length'] ?? 'x', array( 'allowed_classes' => false ) ) && str_starts_with( $sm['_fixture_broken_length'] ?? '', 'a:1:' ), 'serialized meta with a wrong length (search-replace damage)' );

// Encoding.
check( str_contains( $item( 'mojibake-post' )['title'], 'CafÃ©' ) && str_contains( $item( 'mojibake-post' )['content'], 'â€œ' ), 'mojibake in title and content' );
check( str_contains( $item( 'unicode-post' )['content'], '🦀' ) && str_contains( $item( 'unicode-post' )['content'], 'עברית' ), 'correct UTF-8: emoji, RTL, CJK' );

// Dates.
$zero = '0000-00-00 00:00:00';
check( $item( 'draft-post' )['gmt'] === $zero, 'zero post_date_gmt on a draft' );
check( $item( 'zero-gmt-published' )['gmt'] === $zero && 'publish' === $item( 'zero-gmt-published' )['status'], 'zero post_date_gmt on a published post' );
check( str_contains( $sql, "'timezone_string','Australia/Sydney'" ), 'site timezone is not UTC' );

// URL variants.
$u = $item( 'url-variants' )['content'];
foreach ( array(
	'https canonical'   => '"https://' . HOST . '/',
	'http'              => '"http://' . HOST . '/',
	'https www'         => '"https://www.' . HOST . '/',
	'http www'          => '"http://www.' . HOST . '/',
	'protocol-relative' => '"//' . HOST . '/',
	'root-relative'     => '"/about/team/"',
	'?p='               => '/?p=',
	'?page_id='         => '/?page_id=',
	'http upload'       => '"http://' . HOST . '/wp-content/uploads/',
	'fragment'          => '#comments"',
) as $label => $needle ) {
	check( str_contains( $u, $needle ), "internal link: $label" );
}

// Media.
$attachments = $of_type( 'attachment' );
$scaled      = array_filter( $attachments, fn( $a ) => str_ends_with( $a['url'], '-scaled.jpg' ) );
check( count( $scaled ) >= 2, 'two -scaled attachments' );
foreach ( $scaled as $a ) {
	$f = $upload( $a['url'] );
	check( $f && is_file( $f ) && is_file( str_replace( '-scaled.jpg', '.jpg', $f ) ), "-scaled and original both on disk: {$a['slug']}" );
	check( str_contains( $a['meta']['_wp_attachment_metadata'] ?? '', 'original_image' ), "metadata names the original: {$a['slug']}" );
}
check( str_contains( $all_html, '-scaled.jpg"' ), 'content links a -scaled file' );
$team = @unserialize( ( $att['team']['meta'] ?? array() )['_wp_attachment_metadata'] ?? '', array( 'allowed_classes' => false ) );
$missing = $present = 0;
foreach ( is_array( $team ) ? $team['sizes'] : array() as $s ) {
	is_file( "$dir/uploads/" . dirname( $team['file'] ) . '/' . $s['file'] ) ? $present++ : $missing++;
}
check( $missing >= 1 && $present >= 1, 'missing sub-sizes (listed in metadata, absent on disk)', "$missing missing, $present present" );
check( isset( $att['lost'] ) && ! is_file( (string) $upload( $att['lost']['url'] ) ), 'an attachment whose original file is missing' );
check( str_contains( $all_html, 'team-300x200.jpg' ) && str_contains( $all_html, 'wp-image-' . ( $att['lost']['id'] ?? 'none' ) ), 'content references the missing files' );
$bad = array();
foreach ( $attachments as $a ) {
	if ( 'lost' !== $a['slug'] && ! is_file( (string) $upload( $a['url'] ) ) ) {
		$bad[] = $a['url'];
	}
}
check( count( $attachments ) >= 10 && ! $bad, 'every other attachment file is on disk', implode( ', ', $bad ) );
check( count( array_filter( $attachments, fn( $a ) => str_ends_with( $a['url'], '.pdf' ) ) ) === 1, 'a non-image attachment (PDF)' );
check( count( array_filter( $attachments, fn( $a ) => ! isset( $a['meta']['_wp_attachment_image_alt'] ) && str_ends_with( $a['url'], '.jpg' ) ) ) >= 1, 'an image without alt text' );

// Sticky posts.
check( 3 === count( array_filter( $items, fn( $i ) => '1' === $i['sticky'] ) ), 'three sticky posts in the WXR' );
check( preg_match( "/'sticky_posts','a:3:\\{/", $sql ) === 1, 'sticky_posts option in the dump' );

// Shortcodes.
foreach ( array( '[gallery ids=', '[caption id=', '[embed]', '[audio src=', '[video src=', '[[gallery]]', '[acme_button url="/contact/" style=\'primary\' /]', '[unknown_widget color=', '[acme_tabs][acme_tab', '[contact-form-7 ', '[acme_map ' ) as $sc ) {
	check( str_contains( $all_html, $sc ), "shortcode $sc" );
}

// oEmbed lines: a URL alone on a line in classic content (surrounding spaces allowed).
preg_match_all( '~^\s*https?://(?:www\.)?(youtube\.com|youtu\.be|vimeo\.com|twitter\.com|wordpress\.tv)/\S+\s*$~m', $classic, $m );
check( count( array_unique( $m[1] ) ) >= 5, 'oEmbed lines from five providers', implode( ', ', array_unique( $m[1] ) ) );
check( str_contains( $classic, 'stays a link: https://www.youtube.com/' ), 'an inline URL that must not embed' );

// Blocks.
foreach ( array( 'latest-posts', 'archives', 'categories', 'calendar', 'tag-cloud', 'rss' ) as $b ) {
	check( preg_match( "~<!-- wp:$b(?: \\{[^\\n]*\\})? /-->~", $all_html ) === 1, "dynamic block with no saved HTML: $b" );
}
check( preg_match( '~<!-- wp:(latest-comments|archives) -->\s*<!-- /wp:\1 -->~', $all_html ) === 1, 'dynamic block with empty paired delimiters' );
check( str_contains( $all_html, '<!-- wp:acme/pricing-table {' ) && str_contains( $all_html, '<div class="wp-block-acme-pricing-table">' ), 'missing-plugin block with saved HTML' );
check( preg_match( '~<!-- wp:acme/(events-list|newsletter-signup)[^>]*/-->~', $all_html ) === 1, 'missing-plugin void block' );
check( str_contains( $all_html, '<script>' ), 'custom HTML block with a script' );
check( str_contains( $all_html, '<!--more-->' ) && str_contains( $all_html, '<!--nextpage-->' ), 'more and nextpage tags' );

// Posts with extras.
check( 'fixture' === $item( 'password-protected' )['password'], 'a password-protected post' );
$cs = $item( 'comments-post' )['comments'];
$ap = array_column( $cs, 'approved' );
check( in_array( '1', $ap, true ) && in_array( '0', $ap, true ), 'approved and pending comments' );
check( preg_match( "/^INSERT INTO `wpfx_comments` VALUES .*,'spam',/m", $sql ) === 1, 'a spam comment (in the dump; WXR leaves spam out)' );
check( count( array_filter( $cs, fn( $c ) => $c['parent'] > 0 ) ) >= 1 && in_array( 'pingback', array_column( $cs, 'type' ), true ), 'a threaded reply and a pingback' );
check( 'SEO Title From Yoast' === ( $item( 'yoast-post' )['meta']['_yoast_wpseo_title'] ?? '' ) && isset( $item( 'rank-math-post' )['meta']['rank_math_description'] ), 'Yoast and Rank Math meta' );

// Menus and reading settings.
check( count( $of_type( 'nav_menu_item' ) ) >= 12, 'nav menu items' );
// export_wp() writes nav_menu terms twice (the term list, then wxr_nav_menu_terms()): parsers must dedupe.
$menu_terms = array_map( fn( $t ) => $v( 'wp:term_id', $t ), iterator_to_array( $x->query( "/rss/channel/wp:term[wp:term_taxonomy='nav_menu']" ) ) );
check( 2 === count( array_unique( $menu_terms ) ) && 4 === count( $menu_terms ), 'two nav menus, each exported twice', count( $menu_terms ) . ' entries' );
check( str_contains( $sql, "'show_on_front','page'" ) && preg_match( "/'page_for_posts','[1-9]/", $sql ) === 1, 'static front page and posts page' );
check( str_contains( $sql, "'permalink_structure','/%year%/%monthnum%/%postname%/'" ), 'date-based permalinks' );

// The dump.
check( str_contains( $sql, 'CREATE TABLE `wpfx_users`' ) && ! str_contains( $sql, 'CREATE TABLE `wp_' ), 'non-default table prefix (wpfx_)' );
check( preg_match( "/'(auth|secure_auth|logged_in|nonce)_(key|salt)'/", $sql ) === 0 && ! str_contains( $sql, "'session_tokens'" ), 'no salts, keys or session tokens in the dump' );

// Users: each hash is in the expected format and matches its plaintext.
preg_match( '/^INSERT INTO `wpfx_users` VALUES (.+);$/m', $sql, $ins );
preg_match_all( "/\\((\\d+),'((?:[^'\\\\]|\\\\.)*)','((?:[^'\\\\]|\\\\.)*)'/", $ins[1] ?? '', $rows, PREG_SET_ORDER );
$hash_of = array();
foreach ( $rows as $r ) {
	$hash_of[ $r[2] ] = stripcslashes( $r[3] );
}
$formats = array(
	'wp'     => '/^\$wp\$2y\$/',
	'phpass' => '/^\$P\$/',
	'bcrypt' => '/^\$2y\$/',
	'md5'    => '/^[0-9a-f]{32}$/',
);
check( '7.1.3' === $users['wordpress_version'], 'made by WordPress 7.1.3', $users['wordpress_version'] );
foreach ( $users['users'] as $user ) {
	$h = $hash_of[ $user['login'] ] ?? '';
	check( preg_match( $formats[ $user['hash_format'] ], $h ) === 1 && verify( $user['password'], $h ), "user {$user['login']}: {$user['hash_format']} hash verifies" );
}
check( count( array_unique( array_column( $users['users'], 'hash_format' ) ) ) === 4, 'all four hash formats present' );

// PHP's unserialize oracle (E14-03).
$ser      = json_decode( file_get_contents( "$dir/serialized.json" ), true );
$outcomes = array_count_values( array_column( $ser, 'outcome' ) );
$src      = array_column( $ser, null, 'source' );
check( ( $outcomes['ok'] ?? 0 ) >= 20, 'serialized goldens: values PHP unserializes', json_encode( $outcomes ) );
check( 'refused' === ( $src[ 'postmeta:_fixture_foreign_object#' . $item( 'serialized-meta' )['id'] ]['outcome'] ?? '' ), 'serialized goldens: the foreign object is refused' );
check( 'malformed' === ( $src[ 'postmeta:_fixture_broken_length#' . $item( 'serialized-meta' )['id'] ]['outcome'] ?? '' ), 'serialized goldens: the wrong length is malformed' );
check( array( 'colour' => 'red', 'size' => 2 ) === ( $src[ 'postmeta:_fixture_stdclass#' . $item( 'serialized-meta' )['id'] ]['json'] ?? null ), 'serialized goldens: stdClass becomes an object' );
check( isset( $src['options:wpfx_user_roles'], $src['options:cron'] ) && count( array_filter( array_keys( $src ), fn( $k ) => str_starts_with( $k, 'usermeta:wpfx_capabilities#' ) ) ) === 6, 'serialized goldens: roles, cron and every user\'s capabilities' );

// PHP's wpautop oracle (E14-07).
$autop = json_decode( file_get_contents( "$dir/wpautop.json" ), true );
check( count( array_filter( $autop, fn( $a ) => str_starts_with( $a['source'], 'post:' ) ) ) >= 50, 'wpautop goldens: at least 50 classic fixture items', (string) count( $autop ) );

echo "1..$n\n";
exit( $failed ? 1 : 0 );

/* --------------------------------------------- hash verification (no WP) */

function verify( $password, $hash ) {
	if ( str_starts_with( $hash, '$wp$' ) ) { // WordPress 6.8+: bcrypt over base64(HMAC-SHA384)
		return password_verify( base64_encode( hash_hmac( 'sha384', $password, 'wp-sha384', true ) ), substr( $hash, 3 ) );
	}
	if ( str_starts_with( $hash, '$P$' ) ) {
		return phpass( $password, $hash ) === $hash;
	}
	if ( str_starts_with( $hash, '$2y$' ) ) {
		return password_verify( $password, $hash );
	}
	return md5( $password ) === $hash;
}

// phpass portable hashes (PasswordHash::crypt_private).
function phpass( $password, $setting ) {
	$itoa  = './0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
	$count = 1 << strpos( $itoa, $setting[3] );
	$salt  = substr( $setting, 4, 8 );
	$h     = md5( $salt . $password, true );
	do {
		$h = md5( $h . $password, true );
	} while ( --$count );
	$out = '';
	$i   = 0;
	do {
		$value = ord( $h[ $i++ ] );
		$out  .= $itoa[ $value & 0x3f ];
		if ( $i < 16 ) {
			$value |= ord( $h[ $i ] ) << 8;
		}
		$out .= $itoa[ ( $value >> 6 ) & 0x3f ];
		if ( $i++ >= 16 ) {
			break;
		}
		if ( $i < 16 ) {
			$value |= ord( $h[ $i ] ) << 16;
		}
		$out .= $itoa[ ( $value >> 12 ) & 0x3f ];
		if ( $i++ >= 16 ) {
			break;
		}
		$out .= $itoa[ ( $value >> 18 ) & 0x3f ];
	} while ( $i < 16 );
	return substr( $setting, 0, 12 ) . $out;
}
