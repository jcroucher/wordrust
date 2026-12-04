<?php
/*
Plugin Name: Hello Lyrics
Description: Shows a line of a song in the admin, like Hello Dolly.
Version: 1.0
License: GPLv2 or later
*/

function hello_lyrics_line() {
	$lines = array( 'Hello, it is me', 'Well, hello there' );
	return $lines[ wp_rand( 0, count( $lines ) - 1 ) ];
}

function hello_lyrics() {
	printf( '<p id="lyrics">%s</p>', esc_html( hello_lyrics_line() ) );
}
add_action( 'admin_notices', 'hello_lyrics' );

function hello_lyrics_css() {
	echo '<style>#lyrics { float: right; }</style>';
}
add_action( 'admin_head', 'hello_lyrics_css' );
